//! One connection shared by the repositories participating in an auth operation.
//! Dropping an unfinished operation rolls back through SQLx's transaction guard.
use sqlx::{PgConnection, PgPool, Postgres, Transaction, pool::PoolConnection};
use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

pub(crate) type AuthTransaction = Arc<Mutex<Option<CommittedAuthTransaction>>>;

use crate::domain::users::auth::domain::services::{
    AuthDeviceRevocation, AuthRevocations,
};
/// Notices are carried by the SQL transaction and only delivered after commit.
/// Dropping/rolling back the transaction drops its notices as well.
pub(crate) struct CommittedAuthTransaction {
    transaction: Transaction<'static, Postgres>,
    pub notices: Vec<AuthDeviceRevocation>,
    observers: AuthRevocations,
}
impl CommittedAuthTransaction {
    pub fn new(
        transaction: Transaction<'static, Postgres>,
        observers: AuthRevocations,
    ) -> Self {
        Self {
            transaction,
            notices: Vec::new(),
            observers,
        }
    }
    pub fn transaction_mut(&mut self) -> &mut Transaction<'static, Postgres> {
        &mut self.transaction
    }
    pub async fn commit(self) -> Result<(), sqlx::Error> {
        self.transaction.commit().await?;
        self.observers.publish(self.notices);
        Ok(())
    }
}
impl Deref for CommittedAuthTransaction {
    type Target = PgConnection;
    fn deref(&self) -> &PgConnection {
        &self.transaction
    }
}
impl DerefMut for CommittedAuthTransaction {
    fn deref_mut(&mut self) -> &mut PgConnection {
        &mut self.transaction
    }
}

#[derive(Clone)]
pub(crate) enum AuthConnection {
    Pool(PgPool),
    Transaction(AuthTransaction),
}

pub(crate) enum AuthConnectionGuard {
    Pool(PoolConnection<Postgres>),
    Transaction(OwnedMutexGuard<Option<CommittedAuthTransaction>>),
}

impl AuthConnection {
    pub(crate) async fn acquire(&self) -> anyhow::Result<AuthConnectionGuard> {
        match self {
            Self::Pool(pool) => {
                Ok(AuthConnectionGuard::Pool(pool.acquire().await?))
            }
            Self::Transaction(transaction) => {
                let guard = transaction.clone().lock_owned().await;
                anyhow::ensure!(
                    guard.is_some(),
                    "auth transaction already completed"
                );
                Ok(AuthConnectionGuard::Transaction(guard))
            }
        }
    }
}

impl Deref for AuthConnectionGuard {
    type Target = PgConnection;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Pool(connection) => connection,
            Self::Transaction(transaction) => {
                transaction.as_ref().expect("active auth transaction")
            }
        }
    }
}

impl DerefMut for AuthConnectionGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Pool(connection) => connection,
            Self::Transaction(transaction) => {
                transaction.as_mut().expect("active auth transaction")
            }
        }
    }
}

impl AuthConnectionGuard {
    pub(crate) fn committed_notices(
        &mut self,
        notices: Vec<AuthDeviceRevocation>,
        observers: &AuthRevocations,
    ) {
        match self {
            Self::Pool(_) => observers.publish(notices),
            Self::Transaction(transaction) => transaction
                .as_mut()
                .expect("active auth transaction")
                .notices
                .extend(notices),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[sqlx::test]
    async fn revocation_notifications_follow_commit_and_drop_with_rollback(
        pool: PgPool,
    ) {
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observers = AuthRevocations::default();
        let captured = events.clone();
        observers.observe(Arc::new(move |event| {
            captured.lock().unwrap().push(event)
        }));
        let notice = AuthDeviceRevocation {
            account: uuid::Uuid::new_v4(),
            client: uuid::Uuid::new_v4(),
        };
        let mut rolled_back = CommittedAuthTransaction::new(
            pool.begin().await.unwrap(),
            observers.clone(),
        );
        rolled_back.notices.push(notice);
        assert!(events.lock().unwrap().is_empty());
        drop(rolled_back);
        assert!(events.lock().unwrap().is_empty());
        let mut committed = CommittedAuthTransaction::new(
            pool.begin().await.unwrap(),
            observers,
        );
        committed.notices.push(notice);
        assert!(events.lock().unwrap().is_empty());
        committed.commit().await.unwrap();
        assert_eq!(events.lock().unwrap().len(), 1);
    }
}
