//! In-process SSE broadcast registry, one bounded channel per open project.

use std::collections::HashMap;
use std::sync::RwLock;

use core_types::SseEvent;
use tokio::sync::broadcast;

/// Events buffered per subscriber before it is marked lagged.
pub const CHANNEL_CAPACITY: usize = 1024;

#[derive(Default)]
pub struct EventHub {
    channels: RwLock<HashMap<String, broadcast::Sender<SseEvent>>>,
}

impl EventHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a receiver for the project, creating its channel on first subscribe.
    pub fn subscribe(&self, project_id: &str) -> broadcast::Receiver<SseEvent> {
        {
            let channels = self.read_channels();
            if let Some(sender) = channels.get(project_id) {
                return sender.subscribe();
            }
        }
        let mut channels = self.write_channels();
        let sender = channels
            .entry(project_id.to_owned())
            .or_insert_with(|| broadcast::channel(CHANNEL_CAPACITY).0);
        sender.subscribe()
    }

    /// Sends to current subscribers. Projects without subscribers are skipped.
    pub fn publish(&self, project_id: &str, event: SseEvent) {
        let channels = self.read_channels();
        if let Some(sender) = channels.get(project_id) {
            // A send error only means every receiver was dropped.
            let _ = sender.send(event);
        }
    }

    pub fn subscriber_count(&self, project_id: &str) -> usize {
        self.read_channels()
            .get(project_id)
            .map_or_else(|| 0, broadcast::Sender::receiver_count)
    }

    fn read_channels(
        &self,
    ) -> std::sync::RwLockReadGuard<'_, HashMap<String, broadcast::Sender<SseEvent>>> {
        match self.channels.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn write_channels(
        &self,
    ) -> std::sync::RwLockWriteGuard<'_, HashMap<String, broadcast::Sender<SseEvent>>> {
        match self.channels.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::{LaggedEvent, SseEvent};

    #[test]
    fn publish_reaches_subscribers_and_skips_projects_without_them() {
        let hub = EventHub::new();
        hub.publish("nobody", SseEvent::Lagged(LaggedEvent { missed: 1 }));
        assert_eq!(hub.subscriber_count("nobody"), 0);

        let mut receiver = hub.subscribe("proj");
        assert_eq!(hub.subscriber_count("proj"), 1);
        hub.publish("proj", SseEvent::Lagged(LaggedEvent { missed: 3 }));
        let event = receiver.try_recv().expect("event delivered");
        assert_eq!(event, SseEvent::Lagged(LaggedEvent { missed: 3 }));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn lagged_subscribers_see_a_lag_error() {
        let hub = EventHub::new();
        let mut receiver = hub.subscribe("proj");
        for index in 0..(CHANNEL_CAPACITY + 5) {
            hub.publish(
                "proj",
                SseEvent::VerifyProgress(core_types::VerifyProgressEvent {
                    done: index as u32,
                    total: 0,
                    current_endpoint_id: String::new(),
                }),
            );
        }
        let first = receiver.try_recv();
        assert!(matches!(
            first,
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))
        ));
    }
}
