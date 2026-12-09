//! The Activity list: what the notifier recorded, newest first.

use super::Service;
use crate::model::NotificationRecord;
use crate::notify::{Level, Notification};
use crate::store::notifications as ndb;
use crate::Result;
use chrono::{DateTime, Utc};

impl Service {
    /// Records the items in one transaction: Quiet stays unseen, Urgent and
    /// Normal are written already seen, Off is skipped, and so is an item
    /// whose task was deleted meanwhile.
    pub fn record_notifications(&self, items: &[Notification]) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            for n in items {
                if n.level == Level::Off {
                    continue;
                }
                ndb::insert(
                    tx,
                    Some(n.task_id),
                    n.kind,
                    n.level,
                    &n.title,
                    &n.body,
                    now,
                    n.level != Level::Quiet,
                )?;
            }
            Ok(())
        })
    }

    /// Newest first.
    pub fn list_notifications(&self, limit: usize) -> Result<Vec<NotificationRecord>> {
        self.store.tx(|tx| ndb::list(tx, limit))
    }

    pub fn unseen_notification_count(&self) -> Result<usize> {
        self.store.tx(ndb::unseen_count)
    }

    pub fn mark_notifications_seen(&self) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| ndb::mark_seen(tx, now))
    }

    /// Deletes rows created before `older_than`; returns how many.
    pub fn prune_notifications(&self, older_than: DateTime<Utc>) -> Result<usize> {
        self.store.tx(|tx| ndb::prune(tx, older_than))
    }
}
