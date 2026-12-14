//! Message inspection: a tap that records the contents of selected message
//! types, for the editor's Debugger ▸ Messages view.
//!
//! `Messages<T>` isn't reflectable, so contents can't be read generically.
//! Instead each inspected type gets a small reader system that records the
//! message's `Debug` text with the frame it was sent in. Becy's own gameplay
//! messages are inspected out of the box; games add theirs with
//! `app.inspect_messages::<MyMessage>()`.

use bevy::prelude::*;
use std::collections::VecDeque;

/// One recorded message.
#[derive(Clone, Debug, PartialEq)]
pub struct LoggedMessage {
    pub frame: u64,
    /// Short type name, e.g. `TriggerEntered`.
    pub kind: &'static str,
    pub text: String,
}

/// Recent messages of the inspected types (newest last).
#[derive(Resource, Debug)]
pub struct MessageLog {
    pub entries: VecDeque<LoggedMessage>,
    pub capacity: usize,
    /// Stop recording (keep what's there).
    pub paused: bool,
    /// Short names of the inspected types.
    pub kinds: Vec<&'static str>,
    pub frame: u64,
}

impl Default for MessageLog {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: 2000,
            paused: false,
            kinds: Vec::new(),
            frame: 0,
        }
    }
}

impl MessageLog {
    pub fn push(&mut self, kind: &'static str, text: String) {
        if self.paused {
            return;
        }
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        let frame = self.frame;
        self.entries.push_back(LoggedMessage { frame, kind, text });
    }
    /// Messages of a kind sent in the latest recorded frame.
    pub fn count_in_frame(&self, kind: &str, frame: u64) -> usize {
        self.entries
            .iter()
            .rev()
            .take_while(|e| e.frame == frame)
            .filter(|e| e.kind == kind)
            .count()
    }
}

fn short_name<T>() -> &'static str {
    let full = std::any::type_name::<T>();
    let base = full.split('<').next().unwrap_or(full);
    base.rsplit("::").next().unwrap_or(base)
}

fn record<T: Message + std::fmt::Debug>(mut reader: MessageReader<T>, mut log: ResMut<MessageLog>) {
    let kind = short_name::<T>();
    for m in reader.read() {
        log.push(kind, format!("{m:?}"));
    }
}

fn advance_frame(mut log: ResMut<MessageLog>) {
    log.frame += 1;
}

pub trait InspectMessagesExt {
    /// Record `T` messages for the Debugger (needs `T: Debug`).
    fn inspect_messages<T: Message + std::fmt::Debug>(&mut self) -> &mut Self;
}

impl InspectMessagesExt for App {
    fn inspect_messages<T: Message + std::fmt::Debug>(&mut self) -> &mut Self {
        self.init_resource::<MessageLog>();
        let kind = short_name::<T>();
        let mut log = self.world_mut().resource_mut::<MessageLog>();
        if log.kinds.contains(&kind) {
            return self;
        }
        log.kinds.push(kind);
        // `Last`: every gameplay, UI and physics message of the frame is out.
        self.add_systems(Last, record::<T>.before(advance_frame))
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<MessageLog>()
        .add_systems(Last, advance_frame);
    app.inspect_messages::<crate::gameplay::TriggerEntered>()
        .inspect_messages::<crate::gameplay::TriggerExited>()
        .inspect_messages::<crate::interaction::Interacted>()
        .inspect_messages::<crate::interaction::ItemCollected>()
        .inspect_messages::<crate::ui::UiEvent>()
        .inspect_messages::<crate::navigation::AiEvent>()
        .inspect_messages::<crate::audio::AudioCommand>()
        .inspect_messages::<crate::animation::AnimationEventFired>()
        .inspect_messages::<avian3d::prelude::CollisionStart>()
        .inspect_messages::<avian3d::prelude::CollisionEnd>();
}
