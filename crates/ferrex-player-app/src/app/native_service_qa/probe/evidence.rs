//! Owned screenshot ACKs and bounded redacted receipt.
use super::*;

impl Probe {
    pub(super) fn capture(
        &mut self,
        shared: &SharedProbe,
        state: &State,
        name: &'static str,
    ) -> Result<Task<DomainMessage>, String> {
        let id = state
            .windows
            .get(WindowKind::Main)
            .ok_or("normal main window missing")?;
        if self.capture_pending || self.captures.len() >= 4 {
            return Err("QA capture bound/overlap".into());
        }
        self.capture_pending = true;
        let shared = Arc::clone(shared);
        Ok(window::screenshot(id).map(move |shot| {
            let mut probe = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !gates::in_time(probe.started.elapsed(), probe.phase_started) {
                probe.fail("late UI screenshot ACK");
            } else if probe.phase != Phase::Failed {
                match capture::save(&probe.inputs.output, name, shot) {
                    Ok(record) => probe.captures.push(record),
                    Err(error) => probe.fail(error),
                }
            }
            probe.capture_pending = false;
            DomainMessage::NoOp
        }))
    }

    pub(super) fn write_receipt(&mut self) -> Result<(), String> {
        if self.wrote_receipt {
            return Ok(());
        }
        let mut receipt = json!({"schema_version":1,"run_id":self.inputs.manifest["run_id"],
            "source_revision":self.inputs.manifest["source_revision"],"pid":std::process::id(),
            "success":self.phase==Phase::Complete && self.failure.is_none(),"failure":self.failure,
            "elapsed_ms":self.started.elapsed().as_millis(),"stubs":false,"synthetic_auth":false,
            "playback_source_substitution":false,"normal_subscriptions":true,
            "qa_tick_drives_normal_reconcile":true,
            "evidence_boundary":{"ui_pngs":"normal window UI renderer only",
                "compositor":"engine generation plus actual compositor present-submission counters",
                "home_geometry":"fresh read-only existing Main/Home/Continue widget operation; exact fixed-renderer card rectangle inside transformed native clips; initial and both Back native offsets compared; headless capture remains retained geometry only",
                "resume":"earliest accepted position while Playing in the native session generation; loading/transition-only ambiguity rejected",
                "stop":"original playing identity plus verified Stop/reset/return across every app update; quiet identity is never rebased",
                "composed_output_capture":false,"physical_display_or_audio_acceptance":false},
            "bounds":{"total_seconds":180,"phase_seconds":30,"tick_ms":200,"home_rows":64,
                "home_snapshot_bytes":32768,"native_widget_queries":128,"native_widget_fresh_ms":400,"native_widget_callbacks":4096,"native_widget_depth":64,"native_content_metric_tolerance_px":0.125,"native_content_extent_px":262144,"events":64,"engine_samples":128,"receipt_bytes":RECEIPT_BYTES,
                "ui_captures":4,"png_bytes_each":16777216,"logical_extent":[1920,1200],
                "physical_capture_extent":[3840,2400]},
            "events":self.events,"initial_engine_cursor":self.initial_engine_cursor,
            "engine_samples":self.engine_samples,"captures":self.captures});
        let filename = if self.inputs.home.is_none() {
            receipt["schema_version"] = json!(2);
            receipt["scenario"] = json!("library-playback-v1");
            receipt["evidence_boundary"] = json!({
                "ui_pngs":"native main window controls only",
                "input":"normal application messages in a temporary profile",
                "media":"loopback fixture using generated files",
                "resume":"first observed Playing position on the restored queue",
                "composed_output_capture":false,"physical_display_or_audio_acceptance":false
            });
            "library-native-receipt.json"
        } else {
            "desktop038-native-receipt.json"
        };
        let bytes = serde_json::to_vec_pretty(&receipt)
            .map_err(|_| "QA receipt encoding")?;
        if bytes.len() > RECEIPT_BYTES {
            return Err("QA receipt byte bound exceeded".into());
        }
        capture::private_file(&self.inputs.output.join(filename), &bytes)?;
        self.wrote_receipt = true;
        Ok(())
    }
}
