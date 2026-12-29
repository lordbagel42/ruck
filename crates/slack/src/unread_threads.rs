//! The unread threads of each conversation, which show under it in the sidebar.

use std::collections::hash_map::Entry;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::id::{Id, Ts};
use crate::model::Message;

#[derive(Clone, Debug)]
pub struct UnreadThread {
    pub root: Ts,
    /// The newest reply.
    pub latest: Ts,
    /// How many of the replies mention the user.
    pub mentions: u32,
    /// The first message. None until it is loaded.
    pub message: Option<Arc<Message>>,
}

#[derive(Default)]
pub struct UnreadThreads {
    /// Newest first.
    lists: FxHashMap<Id, Vec<UnreadThread>>,
    /// How many each conversation has, as Slack counts them.
    counts: FxHashMap<Id, u32>,
    /// The conversations whose list is not complete.
    stale: Vec<Id>,
    /// Up to where the user read threads. An answer that is on its way still has those.
    read: FxHashMap<(Id, Ts), Ts>,
}

impl UnreadThreads {
    pub fn of(&self, channel: &str) -> &[UnreadThread] {
        self.lists.get(channel).map_or(&[], Vec::as_slice)
    }

    pub fn is_empty(&self) -> bool {
        self.lists.is_empty()
    }

    pub fn get(&self, channel: &str, root: Ts) -> Option<&UnreadThread> {
        self.of(channel).iter().find(|thread| thread.root == root)
    }

    /// Takes the counts from Slack. [`Self::take_stale`] then has the conversations to ask for.
    pub(crate) fn count(&mut self, counts: FxHashMap<Id, u32>) {
        self.lists.retain(|channel, _| counts.contains_key(channel));
        for (channel, count) in &counts {
            let known = self.of(channel).len() as u32;
            if *count != known && self.counts.get(channel) != Some(count) {
                self.stale.push(channel.clone());
            }
        }
        self.counts = counts;
    }

    pub fn take_stale(&mut self) -> Vec<Id> {
        std::mem::take(&mut self.stale)
    }

    /// Puts what Slack answered in place of the lists of these conversations.
    pub fn set(&mut self, channels: &[Id], threads: Vec<(Id, UnreadThread)>) {
        let mut before = Vec::new();
        for channel in channels {
            before.extend(self.lists.remove(channel).unwrap_or_default());
        }
        for (channel, mut thread) in threads {
            if self.is_read(&channel, &thread) {
                continue;
            }
            if thread.message.is_none() {
                let known = before.iter().find(|one| one.root == thread.root);
                thread.message = known.and_then(|one| one.message.clone());
            }
            self.lists.entry(channel).or_default().push(thread);
        }
    }

    fn is_read(&self, channel: &Id, thread: &UnreadThread) -> bool {
        let read = self.read.get(&(channel.clone(), thread.root));
        read.is_some_and(|read| *read >= thread.latest)
    }

    /// The first messages that are not loaded.
    pub fn missing(&self) -> Vec<(Id, Ts)> {
        let all = self.lists.iter();
        let all = all.flat_map(|(channel, list)| list.iter().map(move |thread| (channel, thread)));
        all.filter(|(_, thread)| thread.message.is_none())
            .map(|(channel, thread)| (channel.clone(), thread.root))
            .collect()
    }

    pub fn fill(&mut self, channel: &Id, message: Arc<Message>) {
        if let Some(thread) = self.thread_mut(channel, message.ts) {
            thread.message = Some(message);
        }
    }

    pub(crate) fn messages_mut(&mut self) -> impl Iterator<Item = &mut Arc<Message>> {
        self.lists
            .values_mut()
            .flatten()
            .filter_map(|thread| thread.message.as_mut())
    }

    pub(crate) fn thread_mut(&mut self, channel: &Id, root: Ts) -> Option<&mut UnreadThread> {
        let list = self.lists.get_mut(channel)?;
        list.iter_mut().find(|thread| thread.root == root)
    }

    /// A reply arrived. Its thread goes first.
    pub(crate) fn arrived(&mut self, channel: &Id, mut thread: UnreadThread) {
        if self.is_read(channel, &thread) {
            return;
        }
        let list = self.lists.entry(channel.clone()).or_default();
        if let Some(at) = list.iter().position(|one| one.root == thread.root) {
            let before = list.remove(at);
            thread.mentions += before.mentions;
            thread.message = before.message.or(thread.message);
        } else {
            *self.counts.entry(channel.clone()).or_default() += 1;
        }
        list.insert(0, thread);
    }

    /// The user follows a thread no longer.
    pub(crate) fn forget(&mut self, channel: &Id, root: Ts) {
        if let Some(latest) = self.get(channel, root).map(|thread| thread.latest) {
            self.read(channel, root, latest);
        }
    }

    /// The user read a thread up to here.
    pub(crate) fn read(&mut self, channel: &Id, root: Ts, upto: Ts) {
        let read = self.read.entry((channel.clone(), root)).or_default();
        *read = upto;
        let Entry::Occupied(mut list) = self.lists.entry(channel.clone()) else {
            return;
        };
        let is_read = |thread: &UnreadThread| thread.root == root && thread.latest <= upto;
        if let Some(at) = list.get().iter().position(is_read) {
            list.get_mut().remove(at);
            if let Some(count) = self.counts.get_mut(channel) {
                *count = count.saturating_sub(1);
            }
            if list.get().is_empty() {
                list.remove();
            }
        }
    }
}
