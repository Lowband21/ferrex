//! One connection shared by the repositories participating in an auth operation.
//! Dropping an unfinished operation rolls back through SQLx's transaction guard.
use sqlx::{PgConnection, PgPool, Postgres, Transaction, pool::PoolConnection};
use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

pub(crate) type AuthTransaction =
    Arc<Mutex<Option<Transaction<'static, Postgres>>>>;

#[derive(Clone)]
pub(crate) enum AuthConnection {
    Pool(PgPool),
    Transaction(AuthTransaction),
}

pub(crate) enum AuthConnectionGuard {
    Pool(PoolConnection<Postgres>),
    Transaction(OwnedMutexGuard<Option<Transaction<'static, Postgres>>>),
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
