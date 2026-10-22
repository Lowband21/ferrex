//! Account-serialized non-dispatch reconciliation of retired process attempts.
//! Fenced is explicit server evidence; absence of a response is never evidence.
use super::*;

impl PostgresCompanionRepository {
    pub async fn reconcile_connected_executor_closure(
        &self,
        actor: CompanionActor,
        incarnation: Uuid,
        request: ReconcileExecutorClosure,
    ) -> Result<ExecutorClosureReconciliation> {
        let mut tx = self.connected_command_tx(actor).await?;
        let current =
            Self::connected_own_receiver(&mut tx, actor, incarnation).await?;
        let original = &request.original_request;
        let saved_attempt = sqlx::query("SELECT previous_incarnation,endpoint_incarnation,client_device_id,device_session_id,request FROM companion_closure_attempts WHERE owner_id=$1 AND request_id=$2")
            .bind(actor.owner_id).bind(original.request_id).fetch_optional(&mut *tx).await?;
        if let Some(saved) = &saved_attempt {
            if saved.try_get::<Uuid, _>("client_device_id")?
                != current.client_device_id
                || saved.try_get::<Uuid, _>("device_session_id")?
                    != current.device_session_id
            {
                return Err(CompanionError::NotFound);
            }
            if saved.try_get::<Uuid, _>("endpoint_incarnation")?
                != request.original_endpoint_incarnation
                || saved.try_get::<Uuid, _>("previous_incarnation")?
                    != original.previous_incarnation
                || saved.try_get::<Value, _>("request")?
                    != serde_json::to_value(original)?
            {
                return Err(CompanionError::Conflict(
                    "executor_closure_changed",
                ));
            }
        }
        let committed = sqlx::query("SELECT request,facts,client_device_id,device_session_id FROM companion_executor_closures WHERE owner_id=$1 AND previous_incarnation=$2")
            .bind(actor.owner_id).bind(original.previous_incarnation).fetch_optional(&mut *tx).await?;
        if let Some(committed) = committed {
            if committed.try_get::<Uuid, _>("client_device_id")?
                != current.client_device_id
                || committed.try_get::<Uuid, _>("device_session_id")?
                    != current.device_session_id
            {
                return Err(CompanionError::NotFound);
            }
            if committed.try_get::<Value, _>("request")?
                != serde_json::to_value(original)?
                && saved_attempt.is_none()
            {
                return Err(CompanionError::Conflict(
                    "executor_closure_changed",
                ));
            }
            let facts = serde_json::from_value(committed.try_get("facts")?)?;
            Self::finish(tx, actor).await?;
            return Ok(ExecutorClosureReconciliation::Facts { facts });
        }
        if saved_attempt.is_none() {
            Self::prune_reliable_history(&mut tx, actor.owner_id).await?;
            // This retained request can only reconcile/fence a proven dead
            // executor. It never dispatches playback; a command-window timeout
            // must not make the original recovery identity permanently invalid.
            rules::boundary::validate_id_time(
                request.request_id,
                request.issued_at,
                Self::now(&mut tx).await?,
            )
            .map_err(admission)?;
            if original.version != 1
                || original.request_id.get_version_num() != 7
                || original.previous_incarnation
                    == request.original_endpoint_incarnation
                || original.previous_incarnation == incarnation
                || request.original_endpoint_incarnation == incarnation
            {
                return Err(CompanionError::Invalid("invalid_closure_attempt"));
            }
            let previous = Self::receiver(
                &mut tx,
                actor.owner_id,
                original.previous_incarnation,
            )
            .await?;
            if previous.client_device_id != current.client_device_id
                || previous.device_session_id != current.device_session_id
            {
                return Err(CompanionError::NotFound);
            }
            let ExecutorClosureProof::ExclusiveProcessLock {
                terminated_executor_instance_id,
                ..
            } = &original.proof;
            if !Self::historical_process_fence_is_bound(
                &mut tx,
                actor.owner_id,
                original.previous_incarnation,
                &original.expected,
                *terminated_executor_instance_id,
            )
            .await?
            {
                return Err(CompanionError::Conflict(
                    "executor_closure_changed",
                ));
            }
            let old_endpoint = sqlx::query("SELECT r.client_device_id,r.device_session_id,r.is_current,e.executor_instance_id FROM companion_receivers r LEFT JOIN companion_receiver_executors e ON e.owner_id=r.owner_id AND e.incarnation=r.incarnation WHERE r.owner_id=$1 AND r.incarnation=$2")
                .bind(actor.owner_id).bind(request.original_endpoint_incarnation).fetch_optional(&mut *tx).await?;
            if let Some(endpoint) = old_endpoint {
                if endpoint.try_get::<Uuid, _>("client_device_id")?
                    != current.client_device_id
                    || endpoint.try_get::<Uuid, _>("device_session_id")?
                        != current.device_session_id
                    || endpoint.try_get::<bool, _>("is_current")?
                    || endpoint
                        .try_get::<Option<Uuid>, _>("executor_instance_id")?
                        != Some(original.executor_instance_id)
                {
                    return Err(CompanionError::Conflict(
                        "original_executor_not_fenced",
                    ));
                }
                sqlx::query("UPDATE companion_receivers SET withdrawn=true,is_current=false,control_epoch=control_epoch+1 WHERE owner_id=$1 AND incarnation=$2")
                    .bind(actor.owner_id).bind(request.original_endpoint_incarnation).execute(&mut *tx).await?;
            }
            // If the original endpoint was pruned, server UUID allocation never
            // recreates it. Under this lock it cannot have an in-flight commit.
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM companion_closure_attempts WHERE owner_id=$1")
                .bind(actor.owner_id).fetch_one(&mut *tx).await?;
            if count >= commands::MAX_OPERATIONS {
                return Err(CompanionError::Capacity);
            }
            sqlx::query("INSERT INTO companion_closure_attempts(owner_id,request_id,previous_incarnation,endpoint_incarnation,fenced_by_incarnation,client_device_id,device_session_id,request) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
                .bind(actor.owner_id).bind(original.request_id).bind(original.previous_incarnation).bind(request.original_endpoint_incarnation)
                .bind(incarnation).bind(current.client_device_id).bind(current.device_session_id).bind(serde_json::to_value(original)?).execute(&mut *tx).await?;
        }
        if let Some(replacement) = &request.replacement {
            let (
                ExecutorClosureProof::ExclusiveProcessLock {
                    witness_id: original_witness,
                    terminated_executor_instance_id: original_terminated,
                    ..
                },
                ExecutorClosureProof::ExclusiveProcessLock {
                    witness_id,
                    terminated_executor_instance_id,
                    ..
                },
            ) = (&original.proof, &replacement.proof);
            if replacement.previous_incarnation != original.previous_incarnation
                || replacement.expected != original.expected
                || replacement.request_id == original.request_id
                || witness_id != original_witness
                || terminated_executor_instance_id != original_terminated
            {
                return Err(CompanionError::Conflict(
                    "retained_death_provenance_changed",
                ));
            }
        }
        Self::finish(tx, actor).await?;
        if let Some(replacement) = request.replacement {
            let facts = self
                .close_previous_connected_executor(
                    actor,
                    incarnation,
                    replacement,
                )
                .await?;
            return Ok(ExecutorClosureReconciliation::Facts { facts });
        }
        Ok(ExecutorClosureReconciliation::Fenced {
            original_request_id: original.request_id,
            previous_incarnation: original.previous_incarnation,
            original_endpoint_incarnation: request
                .original_endpoint_incarnation,
            current_incarnation: incarnation,
            replacement_required: true,
        })
    }
}
