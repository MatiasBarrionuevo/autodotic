//! Desktop notification abstraction; the app supplies the real implementation.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub task_id: i64,
}

pub trait Notifier: Send + Sync {
    fn notify(&self, n: Notification);
}

/// Collects notifications for assertions in tests.
#[cfg(feature = "testing")]
#[derive(Debug, Default)]
pub struct RecordingNotifier(std::sync::Mutex<Vec<Notification>>);

#[cfg(feature = "testing")]
impl RecordingNotifier {
    pub fn all(&self) -> Vec<Notification> {
        self.0.lock().unwrap().clone()
    }
}

#[cfg(feature = "testing")]
impl Notifier for RecordingNotifier {
    fn notify(&self, n: Notification) {
        self.0.lock().unwrap().push(n);
    }
}
