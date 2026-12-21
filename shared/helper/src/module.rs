//! Module trait, context and the shared topic hub.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use glance_protocol::{
    Ident, Module as ModuleInfoType, Permissions, ServerMessage, Topic, encode_server,
};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::watch;
use tokio::time::Instant;

/// Boxed future used by module methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
/// Future returned by an action handler.
pub type ActionFuture<'a> = BoxFuture<'a, Result<(), String>>;
/// Module metadata announced in `welcome`.
pub type ModuleInfo = ModuleInfoType;

const MAX_TOPICS_PER_MODULE: usize = 64;
const MAX_ACTIONS_PER_MODULE: usize = 64;

/// Permission an action needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionPermission {
    /// Requires the phone's media permission.
    Media,
    /// Requires the phone's actions permission.
    Actions,
}

impl ActionPermission {
    /// Returns whether the permissions allow this action.
    pub fn allowed(self, permissions: &Permissions) -> bool {
        match self {
            Self::Media => permissions.media,
            Self::Actions => permissions.actions,
        }
    }
}

/// One helper module with metadata, a collector and optional actions.
pub trait Module: Send + Sync {
    /// Returns the module id, topics and actions.
    fn info(&self) -> ModuleInfo;

    /// Returns the permission its actions need.
    fn action_permission(&self) -> ActionPermission;

    /// Runs the collector until cancelled or the helper stops.
    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()>;

    /// Handles one action; modules without actions keep the default refusal.
    fn handle_action(&self, _action: &Ident) -> ActionFuture<'_> {
        Box::pin(async { Err("action is not available".to_string()) })
    }
}

/// Error starting modules.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum HubError {
    /// Two modules use the same id.
    #[error("duplicate module id {0}")]
    DuplicateModule(Ident),
    /// Two modules or one module declare the same topic.
    #[error("duplicate topic {0}")]
    DuplicateTopic(Topic),
    /// A module declares more than 64 topics or actions.
    #[error("module {0} declares too many topics or actions")]
    TooManyItems(Ident),
    /// A module id, topic or action id is not valid protocol metadata.
    #[error("module metadata is invalid")]
    InvalidMetadata,
}

/// Context passed to a running module collector.
#[derive(Clone)]
pub struct ModuleContext {
    hub: Hub,
    module_id: Ident,
}

impl ModuleContext {
    /// Publishes the latest value for one of this module's topics.
    pub fn publish(&self, topic: &Topic, value: Value, ttl: Duration) {
        self.hub
            .publish(&self.module_id, topic, value, ttl, Instant::now());
    }

    /// Waits until at least one phone subscribes to the topic.
    pub async fn wanted(&self, topic: &Topic) {
        self.hub.wanted(topic).await;
    }

    /// Returns true if at least one phone currently subscribes to the topic.
    pub fn is_wanted(&self, topic: &Topic) -> bool {
        self.hub.is_wanted(topic)
    }
}

#[derive(Clone)]
struct StoredValue {
    value: Value,
    published_at: Instant,
    ttl_ms: u64,
    version: u64,
}

struct ModuleEntry {
    info: ModuleInfo,
    permission: ActionPermission,
    module: Arc<dyn Module>,
}

struct Subscriber {
    topics: BTreeSet<Topic>,
}

struct HubState {
    modules: Vec<ModuleEntry>,
    topic_owner: HashMap<Topic, Ident>,
    values: HashMap<Topic, StoredValue>,
    subscribers: HashMap<u64, Subscriber>,
    wanted_counts: HashMap<Topic, usize>,
    next_conn_id: u64,
    next_value_version: u64,
}

#[derive(Clone)]
pub(crate) struct Hub {
    state: Arc<Mutex<HubState>>,
    wanted_tx: Arc<watch::Sender<u64>>,
    updates_tx: Arc<watch::Sender<u64>>,
}

/// One pending update ready to send to a phone.
pub(crate) struct PendingUpdate {
    pub topic: Topic,
    pub value: Value,
    pub age_ms: u64,
    pub ttl_ms: u64,
}

/// Target of a validated command.
pub(crate) struct ActionTarget {
    pub module: Arc<dyn Module>,
    pub permission: ActionPermission,
}

/// Snapshot of module status for the helper status command.
#[derive(Clone, Debug)]
pub struct ModuleSnapshot {
    pub id: Ident,
    pub topics: Vec<TopicStatusSnapshot>,
}

/// Snapshot of one topic status.
#[derive(Clone, Debug)]
pub struct TopicStatusSnapshot {
    pub topic: Topic,
    pub last_age: Option<Duration>,
}

pub(crate) type ModuleRuntime = (Arc<dyn Module>, ModuleContext);

impl Hub {
    pub(crate) fn new(
        modules: Vec<Box<dyn Module>>,
    ) -> Result<(Hub, Vec<ModuleRuntime>), HubError> {
        let mut entries = Vec::new();
        let mut topic_owner = HashMap::new();
        let mut seen_modules = BTreeSet::new();
        let mut runtime_modules = Vec::new();
        for boxed in modules {
            let module: Arc<dyn Module> = Arc::from(boxed);
            let info = module.info();
            if info.id.as_str().is_empty()
                || info.id.as_str().len() > 64
                || info.topics.len() > MAX_TOPICS_PER_MODULE
                || info.actions.len() > MAX_ACTIONS_PER_MODULE
            {
                return Err(HubError::TooManyItems(info.id));
            }
            if !seen_modules.insert(info.id.clone()) {
                return Err(HubError::DuplicateModule(info.id));
            }
            for topic in &info.topics {
                if topic.as_str().is_empty() || topic.as_str().len() > 64 {
                    return Err(HubError::InvalidMetadata);
                }
                if topic_owner.insert(topic.clone(), info.id.clone()).is_some() {
                    return Err(HubError::DuplicateTopic(topic.clone()));
                }
            }
            let mut seen_actions = BTreeSet::new();
            for action in &info.actions {
                if action.label.is_empty() || action.label.chars().count() > 64 {
                    return Err(HubError::InvalidMetadata);
                }
                if !seen_actions.insert(action.id.clone()) {
                    return Err(HubError::InvalidMetadata);
                }
            }
            let permission = module.action_permission();
            let id = info.id.clone();
            entries.push(ModuleEntry {
                info,
                permission,
                module: Arc::clone(&module),
            });
            runtime_modules.push((id, module));
        }

        let (wanted_tx, _) = watch::channel(0u64);
        let (updates_tx, _) = watch::channel(0u64);
        let hub = Hub {
            state: Arc::new(Mutex::new(HubState {
                modules: entries,
                topic_owner,
                values: HashMap::new(),
                subscribers: HashMap::new(),
                wanted_counts: HashMap::new(),
                next_conn_id: 1,
                next_value_version: 1,
            })),
            wanted_tx: Arc::new(wanted_tx),
            updates_tx: Arc::new(updates_tx),
        };
        let runtimes = runtime_modules
            .into_iter()
            .map(|(module_id, module)| {
                (
                    module,
                    ModuleContext {
                        hub: hub.clone(),
                        module_id,
                    },
                )
            })
            .collect();
        Ok((hub, runtimes))
    }

    pub(crate) fn modules_info(&self) -> Vec<ModuleInfo> {
        match self.state.lock() {
            Ok(state) => state
                .modules
                .iter()
                .map(|entry| entry.info.clone())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    pub(crate) fn resolve_action(
        &self,
        module_id: &Ident,
        action_id: &Ident,
    ) -> Option<ActionTarget> {
        let state = self.state.lock().ok()?;
        let entry = state
            .modules
            .iter()
            .find(|entry| &entry.info.id == module_id)?;
        if !entry
            .info
            .actions
            .iter()
            .any(|action| &action.id == action_id)
        {
            return None;
        }
        Some(ActionTarget {
            module: Arc::clone(&entry.module),
            permission: entry.permission,
        })
    }

    pub(crate) fn has_module(&self, module_id: &Ident) -> bool {
        self.state.lock().is_ok_and(|state| {
            state
                .modules
                .iter()
                .any(|entry| &entry.info.id == module_id)
        })
    }

    pub(crate) fn has_action(&self, module_id: &Ident, action_id: &Ident) -> bool {
        self.state.lock().is_ok_and(|state| {
            state.modules.iter().any(|entry| {
                &entry.info.id == module_id
                    && entry
                        .info
                        .actions
                        .iter()
                        .any(|action| &action.id == action_id)
            })
        })
    }

    pub(crate) fn subscribe_updates(&self) -> watch::Receiver<u64> {
        self.updates_tx.subscribe()
    }

    pub(crate) fn register_subscriber(&self, topics: &[Topic]) -> (u64, Vec<Topic>) {
        let Ok(mut state) = self.state.lock() else {
            return (0, Vec::new());
        };
        let id = state.next_conn_id;
        state.next_conn_id = state.next_conn_id.wrapping_add(1);
        let clean: BTreeSet<Topic> = topics
            .iter()
            .filter(|topic| state.topic_owner.contains_key(*topic))
            .cloned()
            .collect();
        for topic in &clean {
            *state.wanted_counts.entry(topic.clone()).or_insert(0) += 1;
        }
        let clean_vec: Vec<Topic> = clean.iter().cloned().collect();
        state.subscribers.insert(id, Subscriber { topics: clean });
        drop(state);
        self.notify_wanted();
        (id, clean_vec)
    }

    pub(crate) fn set_subscriptions(&self, id: u64, topics: &[Topic]) -> Vec<Topic> {
        let Ok(mut state) = self.state.lock() else {
            return Vec::new();
        };
        let clean: BTreeSet<Topic> = topics
            .iter()
            .filter(|topic| state.topic_owner.contains_key(*topic))
            .cloned()
            .collect();
        let Some(old) = state
            .subscribers
            .get(&id)
            .map(|subscriber| subscriber.topics.clone())
        else {
            return Vec::new();
        };
        if let Some(subscriber) = state.subscribers.get_mut(&id) {
            subscriber.topics = clean.clone();
        }
        for topic in old.difference(&clean) {
            decrement_count(&mut state.wanted_counts, topic);
        }
        for topic in clean.difference(&old) {
            *state.wanted_counts.entry(topic.clone()).or_insert(0) += 1;
        }
        drop(state);
        self.notify_wanted();
        clean.into_iter().collect()
    }

    pub(crate) fn remove_subscriber(&self, id: u64) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let Some(subscriber) = state.subscribers.remove(&id) else {
            return;
        };
        for topic in subscriber.topics {
            decrement_count(&mut state.wanted_counts, &topic);
        }
        drop(state);
        self.notify_wanted();
    }

    fn notify_wanted(&self) {
        let current = self.wanted_tx.borrow().wrapping_add(1);
        self.wanted_tx.send_replace(current);
    }

    pub(crate) fn is_wanted(&self, topic: &Topic) -> bool {
        match self.state.lock() {
            Ok(state) => state.wanted_counts.get(topic).copied().unwrap_or(0) > 0,
            Err(_) => false,
        }
    }

    pub(crate) async fn wanted(&self, topic: &Topic) {
        let mut rx = self.wanted_tx.subscribe();
        loop {
            if self.is_wanted(topic) {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    pub(crate) fn publish(
        &self,
        module_id: &Ident,
        topic: &Topic,
        value: Value,
        ttl: Duration,
        now: Instant,
    ) {
        let ttl_ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX);
        let message = ServerMessage::Update {
            topic: topic.clone(),
            value: value.clone(),
            age_ms: 0,
            ttl_ms,
        };
        if encode_server(&message).is_err() {
            tracing::warn!(topic = %topic, "topic value does not fit in a server message; not published");
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let allowed = state
            .topic_owner
            .get(topic)
            .is_some_and(|owner| owner == module_id);
        if !allowed {
            tracing::warn!(topic = %topic, "module published unknown topic; ignored");
            return;
        }
        let version = state.next_value_version;
        state.next_value_version = state.next_value_version.wrapping_add(1);
        state.values.insert(
            topic.clone(),
            StoredValue {
                value,
                published_at: now,
                ttl_ms,
                version,
            },
        );
        drop(state);
        let current = self.updates_tx.borrow().wrapping_add(1);
        self.updates_tx.send_replace(current);
    }

    pub(crate) fn pending_updates(
        &self,
        topics: &[Topic],
        sent_versions: &mut HashMap<Topic, u64>,
        force: bool,
        now: Instant,
    ) -> Vec<PendingUpdate> {
        let Ok(state) = self.state.lock() else {
            return Vec::new();
        };
        let mut updates = Vec::new();
        for topic in topics {
            let Some(stored) = state.values.get(topic) else {
                continue;
            };
            let already_sent = sent_versions.get(topic).copied() == Some(stored.version);
            if !force && already_sent {
                continue;
            }
            sent_versions.insert(topic.clone(), stored.version);
            let age = now.saturating_duration_since(stored.published_at);
            let age_ms = u64::try_from(age.as_millis()).unwrap_or(u64::MAX);
            if age_ms < stored.ttl_ms {
                updates.push(PendingUpdate {
                    topic: topic.clone(),
                    value: stored.value.clone(),
                    age_ms,
                    ttl_ms: stored.ttl_ms,
                });
            }
        }
        updates
    }

    pub(crate) fn module_snapshots(&self) -> Vec<ModuleSnapshot> {
        let Ok(state) = self.state.lock() else {
            return Vec::new();
        };
        let now = Instant::now();
        state
            .modules
            .iter()
            .map(|entry| ModuleSnapshot {
                id: entry.info.id.clone(),
                topics: entry
                    .info
                    .topics
                    .iter()
                    .map(|topic| TopicStatusSnapshot {
                        topic: topic.clone(),
                        last_age: state
                            .values
                            .get(topic)
                            .map(|stored| now.saturating_duration_since(stored.published_at)),
                    })
                    .collect(),
            })
            .collect()
    }
}

fn decrement_count(counts: &mut HashMap<Topic, usize>, topic: &Topic) {
    if let Some(count) = counts.get_mut(topic) {
        if *count <= 1 {
            counts.remove(topic);
        } else {
            *count -= 1;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_protocol::MAX_SERVER_BYTES;
    use serde_json::json;

    struct StubModule {
        info: ModuleInfo,
    }

    impl Module for StubModule {
        fn info(&self) -> ModuleInfo {
            self.info.clone()
        }

        fn action_permission(&self) -> ActionPermission {
            ActionPermission::Actions
        }

        fn run(&self, _ctx: ModuleContext) -> BoxFuture<'_, ()> {
            Box::pin(async { std::future::pending::<()>().await })
        }
    }

    fn stub(id: &str, topics: &[&str]) -> Box<dyn Module> {
        stub_full(id, topics, &[])
    }

    fn stub_full(id: &str, topics: &[&str], actions: &[(&str, &str)]) -> Box<dyn Module> {
        Box::new(StubModule {
            info: ModuleInfo {
                id: Ident::parse(id).unwrap(),
                topics: topics
                    .iter()
                    .map(|topic| Topic::parse(topic).unwrap())
                    .collect(),
                actions: actions
                    .iter()
                    .map(|(id, label)| glance_protocol::Action {
                        id: Ident::parse(id).unwrap(),
                        label: (*label).to_string(),
                    })
                    .collect(),
            },
        })
    }

    #[test]
    fn duplicate_ids_and_topics_rejected() {
        let error = match Hub::new(vec![stub("one", &["system"]), stub("one", &["docker"])]) {
            Err(error) => error,
            Ok(_) => panic!("duplicate module id accepted"),
        };
        assert!(matches!(error, HubError::DuplicateModule(id) if id.as_str() == "one"));

        let error = match Hub::new(vec![stub("one", &["system"]), stub("two", &["system"])]) {
            Err(error) => error,
            Ok(_) => panic!("duplicate topic accepted"),
        };
        assert!(matches!(error, HubError::DuplicateTopic(topic) if topic.as_str() == "system"));
    }

    #[test]
    fn latest_value_age_ttl_expiry_and_wanted_counts() {
        let (hub, _runtimes) = Hub::new(vec![stub("one", &["system"])]).unwrap();
        let topic = Topic::parse("system").unwrap();
        let module_id = Ident::parse("one").unwrap();
        let now = Instant::now();
        assert!(!hub.is_wanted(&topic));
        let (id, clean) = hub.register_subscriber(std::slice::from_ref(&topic));
        assert_eq!(clean, vec![topic.clone()]);
        assert!(hub.is_wanted(&topic));

        let mut sent = HashMap::new();
        assert!(
            hub.pending_updates(std::slice::from_ref(&topic), &mut sent, true, now)
                .is_empty()
        );
        hub.publish(
            &module_id,
            &topic,
            json!({"value": 1}),
            Duration::from_secs(1),
            now,
        );
        let fresh = hub.pending_updates(
            std::slice::from_ref(&topic),
            &mut sent,
            true,
            now + Duration::from_millis(400),
        );
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].age_ms, 400);
        assert_eq!(fresh[0].ttl_ms, 1000);
        assert_eq!(fresh[0].value, json!({"value": 1}));

        let mut sent_again = HashMap::new();
        assert!(
            hub.pending_updates(
                std::slice::from_ref(&topic),
                &mut sent_again,
                true,
                now + Duration::from_millis(1100)
            )
            .is_empty()
        );

        // A second publish is skipped unless forced after it was already sent.
        hub.publish(
            &module_id,
            &topic,
            json!({"value": 2}),
            Duration::from_secs(1),
            now,
        );
        assert_eq!(
            hub.pending_updates(std::slice::from_ref(&topic), &mut sent, false, now)
                .len(),
            1
        );
        assert!(
            hub.pending_updates(std::slice::from_ref(&topic), &mut sent, false, now)
                .is_empty()
        );

        hub.remove_subscriber(id);
        assert!(!hub.is_wanted(&topic));
    }

    #[test]
    fn oversized_value_is_not_published() {
        let (hub, _runtimes) = Hub::new(vec![stub("one", &["system"])]).unwrap();
        let topic = Topic::parse("system").unwrap();
        let module_id = Ident::parse("one").unwrap();
        let now = Instant::now();
        hub.publish(
            &module_id,
            &topic,
            serde_json::Value::String("x".repeat(MAX_SERVER_BYTES + 1)),
            Duration::from_secs(10),
            now,
        );
        let mut sent = HashMap::new();
        assert!(
            hub.pending_updates(&[topic], &mut sent, true, now)
                .is_empty()
        );
    }

    #[test]
    fn unknown_topic_subscriptions_are_ignored() {
        let (hub, _runtimes) = Hub::new(vec![stub("one", &["system"])]).unwrap();
        let known = Topic::parse("system").unwrap();
        let unknown = Topic::parse("missing").unwrap();
        let (id, clean) = hub.register_subscriber(&[known.clone(), unknown]);
        assert_eq!(clean, vec![known.clone()]);
        let replaced = hub.set_subscriptions(id, &[Topic::parse("other").unwrap()]);
        assert!(replaced.is_empty());
        assert!(!hub.is_wanted(&known));
        hub.remove_subscriber(id);
    }

    #[test]
    fn action_permission_checks_the_granted_permissions() {
        let media = ActionPermission::Media;
        assert!(media.allowed(&Permissions {
            media: true,
            ..Permissions::default()
        }));
        assert!(!media.allowed(&Permissions::default()));
        let actions = ActionPermission::Actions;
        assert!(actions.allowed(&Permissions {
            actions: true,
            ..Permissions::default()
        }));
        assert!(!actions.allowed(&Permissions::default()));
    }

    fn hub_error(modules: Vec<Box<dyn Module>>) -> HubError {
        match Hub::new(modules) {
            Err(error) => error,
            Ok(_) => panic!("expected a hub error"),
        }
    }

    #[test]
    fn module_and_topic_limits_are_rejected() {
        let topics: Vec<String> = (0..65).map(|index| format!("t{index}")).collect();
        let topics: Vec<&str> = topics.iter().map(String::as_str).collect();
        let error = hub_error(vec![stub("one", &topics)]);
        assert!(matches!(error, HubError::TooManyItems(id) if id.as_str() == "one"));

        let actions: Vec<(String, String)> = (0..65)
            .map(|index| (format!("a{index}"), format!("Action {index}")))
            .collect();
        let actions: Vec<(&str, &str)> = actions
            .iter()
            .map(|(id, label)| (id.as_str(), label.as_str()))
            .collect();
        let error = hub_error(vec![stub_full("one", &[], &actions)]);
        assert!(matches!(error, HubError::TooManyItems(id) if id.as_str() == "one"));

        for actions in [
            vec![("ping", "")],
            vec![("ping", "Ping"), ("ping", "Again")],
        ] {
            let error = hub_error(vec![stub_full("one", &[], &actions)]);
            assert!(matches!(error, HubError::InvalidMetadata));
        }
        let long_label = "l".repeat(65);
        let error = hub_error(vec![stub_full("one", &[], &[("ping", &long_label)])]);
        assert!(matches!(error, HubError::InvalidMetadata));
    }

    #[test]
    fn module_and_action_lookups() {
        let (hub, _runtimes) =
            Hub::new(vec![stub_full("one", &["system"], &[("ping", "Ping")])]).unwrap();
        let one = Ident::parse("one").unwrap();
        let two = Ident::parse("two").unwrap();
        let ping = Ident::parse("ping").unwrap();
        let other = Ident::parse("other").unwrap();
        assert!(hub.has_module(&one));
        assert!(!hub.has_module(&two));
        assert!(hub.has_action(&one, &ping));
        assert!(!hub.has_action(&one, &other));
        assert!(!hub.has_action(&two, &ping));

        let target = hub.resolve_action(&one, &ping).unwrap();
        assert_eq!(target.permission, ActionPermission::Actions);
        assert!(hub.resolve_action(&one, &other).is_none());
        assert!(hub.resolve_action(&two, &ping).is_none());

        let infos = hub.modules_info();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].id.as_str(), "one");
        assert_eq!(infos[0].topics[0].as_str(), "system");
        assert_eq!(infos[0].actions[0].label, "Ping");
    }

    #[test]
    fn subscriptions_move_between_topics() {
        let (hub, _runtimes) = Hub::new(vec![stub("one", &["system", "other"])]).unwrap();
        let system = Topic::parse("system").unwrap();
        let other = Topic::parse("other").unwrap();
        let (id, clean) = hub.register_subscriber(std::slice::from_ref(&system));
        assert_eq!(clean, vec![system.clone()]);
        assert!(hub.is_wanted(&system));
        let clean = hub.set_subscriptions(id, std::slice::from_ref(&other));
        assert_eq!(clean, vec![other.clone()]);
        assert!(!hub.is_wanted(&system));
        assert!(hub.is_wanted(&other));
        hub.remove_subscriber(id);
        assert!(!hub.is_wanted(&other));
        // Removing twice and setting an unknown id change nothing.
        hub.remove_subscriber(id);
        assert!(hub.set_subscriptions(id, &[system]).is_empty());
    }

    #[tokio::test]
    async fn wanted_wakes_when_a_phone_subscribes() {
        let (hub, _runtimes) = Hub::new(vec![stub("one", &["system"])]).unwrap();
        let topic = Topic::parse("system").unwrap();
        let waiting = tokio::spawn({
            let hub = hub.clone();
            let topic = topic.clone();
            async move { hub.wanted(&topic).await }
        });
        let (id, _) = hub.register_subscriber(&[topic]);
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .unwrap()
            .unwrap();
        hub.remove_subscriber(id);
    }

    #[tokio::test]
    async fn module_context_publishes_and_sees_subscriptions() {
        let (hub, runtimes) = Hub::new(vec![stub("one", &["system"])]).unwrap();
        let (_module, ctx) = &runtimes[0];
        let topic = Topic::parse("system").unwrap();
        assert!(!ctx.is_wanted(&topic));
        let (id, _) = hub.register_subscriber(std::slice::from_ref(&topic));
        assert!(ctx.is_wanted(&topic));
        ctx.publish(&topic, json!({"n": 1}), Duration::from_secs(5));
        let mut sent = HashMap::new();
        let updates = hub.pending_updates(
            std::slice::from_ref(&topic),
            &mut sent,
            true,
            Instant::now(),
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].value, json!({"n": 1}));
        hub.remove_subscriber(id);
    }

    #[test]
    fn publish_from_the_wrong_module_is_ignored() {
        let (hub, _runtimes) = Hub::new(vec![stub("one", &["system"])]).unwrap();
        let topic = Topic::parse("system").unwrap();
        hub.publish(
            &Ident::parse("two").unwrap(),
            &topic,
            json!({"x": 1}),
            Duration::from_secs(1),
            Instant::now(),
        );
        let mut sent = HashMap::new();
        assert!(
            hub.pending_updates(&[topic], &mut sent, true, Instant::now())
                .is_empty()
        );
    }

    #[test]
    fn module_snapshots_show_last_age() {
        let (hub, _runtimes) = Hub::new(vec![stub("one", &["system", "other"])]).unwrap();
        let snapshots = hub.module_snapshots();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].id.as_str(), "one");
        assert!(
            snapshots[0]
                .topics
                .iter()
                .all(|topic| topic.last_age.is_none())
        );

        hub.publish(
            &Ident::parse("one").unwrap(),
            &Topic::parse("system").unwrap(),
            json!(1),
            Duration::from_secs(60),
            Instant::now(),
        );
        let snapshots = hub.module_snapshots();
        assert!(snapshots[0].topics[0].last_age.is_some());
        assert!(snapshots[0].topics[1].last_age.is_none());
    }

    #[tokio::test]
    async fn default_action_handler_refuses() {
        let module = stub("one", &[]);
        let outcome = module.handle_action(&Ident::parse("ping").unwrap()).await;
        assert_eq!(outcome, Err("action is not available".to_string()));
    }
}
