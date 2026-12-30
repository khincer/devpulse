//! Makes deleted text leave the disk. `secure_delete` overwrites it in the database, but the
//! write-ahead log keeps older copies of its pages until a checkpoint empties it.
use sqlx::{
    ConnectOptions, Connection, Sqlite, SqliteConnection, SqlitePool, Transaction,
    sqlite::SqliteConnectOptions,
};
use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
    time::Duration,
};

/// Empties the write-ahead log if nobody is using it. This is best effort: while another
/// connection reads, nothing happens, and the next removal or start tries again.
///
/// It uses its own connection, which never waits for a lock. A pooled one would need its
/// timeout changed and restored, even if this call were cancelled in between.
pub(super) async fn empty_log(options: &SqliteConnectOptions) {
    let options = options
        .clone()
        .create_if_missing(false)
        .busy_timeout(Duration::ZERO);
    let Ok(mut connection) = options.connect().await else {
        return;
    };
    let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&mut connection)
        .await;
    let _ = connection.close().await;
}

/// A write transaction that can delete approval details or sessions. Once it is committed, the
/// text it deleted is erased from disk. A failure to erase never changes the result.
pub(super) struct ErasingWrite {
    transaction: Transaction<'static, Sqlite>,
    options: Arc<SqliteConnectOptions>,
    /// The details stored when the transaction began. One that is both added and deleted
    /// inside it never reaches the disk.
    details: Vec<String>,
    removed: bool,
}

impl ErasingWrite {
    pub(super) async fn begin(pool: &SqlitePool) -> Result<Self, sqlx::Error> {
        let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
        Ok(Self {
            details: details(&mut transaction).await?,
            transaction,
            options: pool.connect_options(),
            removed: false,
        })
    }

    /// Sessions were deleted, and their prompts and events with them.
    pub(super) fn sessions_removed(&mut self) {
        self.removed = true;
    }

    pub(super) async fn commit(mut self) -> Result<(), sqlx::Error> {
        if !self.removed && !self.details.is_empty() {
            let left = details(&mut self.transaction).await?;
            self.removed = self.details.iter().any(|id| !left.contains(id));
        }
        self.transaction.commit().await?;
        if self.removed {
            empty_log(&self.options).await;
        }
        Ok(())
    }
}

impl Deref for ErasingWrite {
    type Target = SqliteConnection;
    fn deref(&self) -> &SqliteConnection {
        &self.transaction
    }
}

impl DerefMut for ErasingWrite {
    fn deref_mut(&mut self) -> &mut SqliteConnection {
        &mut self.transaction
    }
}

async fn details(connection: &mut SqliteConnection) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT approval_id FROM session_approval_details")
        .fetch_all(connection)
        .await
}
