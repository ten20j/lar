//! `LarHub`: the running program as the API and UI see it (card W2).
//! Card W1 builds one in `serve.rs` with [`LarHub::new`].
//!
//! Disk work (plugin files, `secrets.yaml`) runs in `spawn_blocking`, because Lar's runtime has
//! one thread. The two exceptions are the sync trait methods `plugins()` and `plugin_form()`,
//! which read a few small files; the trait is sync, so they can't wait.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use lar_api::{Hub, HubError, PluginFileView, PluginForm, PluginInfo, SaveOutcome};
use lar_automation::{RunError, Runner};
use lar_config::{PluginFile, render_ui_plugin_file};
use lar_core::{ActionDispatcher, ActionRegistry, DispatchError, StateReader, Supervisor};
use lar_plugin_api::{
    ActionCall, AutomationInfo, Integration, PluginConfig, PluginError, Redactor, RunRecord,
};
use serde_json::{Map, Value};
use tracing::warn;

use crate::plugins;

/// What the hub is built from; all of it exists once `serve` has started the plugins and the runner.
pub struct LarHubDeps {
    /// Current states.
    pub states: Arc<dyn StateReader>,
    /// Starts, replaces and reports on plugins.
    pub supervisor: Arc<Supervisor>,
    /// Knows which plugin owns which action.
    pub registry: Arc<ActionRegistry>,
    /// Runs automations and scripts.
    pub runner: Arc<Runner>,
    /// The config directory, where plugin files are saved.
    pub config_dir: PathBuf,
    /// The history reader, or None when history is off.
    pub history: Option<Arc<dyn lar_history::HistoryReader>>,
}

/// The `Hub` of the real program.
pub struct LarHub {
    deps: LarHubDeps,
}

const HAND_WRITTEN: &str = "this file was written by hand; edit it as text";

impl LarHub {
    /// A hub over the running parts of the program.
    pub fn new(deps: LarHubDeps) -> Self {
        Self { deps }
    }

    fn plugin(domain: &str) -> Result<Box<dyn Integration>, Vec<String>> {
        plugins::new_plugin(domain).ok_or_else(|| vec![format!("no plugin named `{domain}`")])
    }

    /// Validates (already-loaded) `config` with a fresh plugin, then writes with `write` and
    /// applies the file as it is on disk afterwards.
    async fn validate_write_apply(
        &self,
        domain: &str,
        config: &PluginConfig,
        redact: &Redactor,
        write: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
    ) -> Result<SaveOutcome, Vec<String>> {
        Supervisor::validate(Self::plugin(domain)?, config)
            .await
            .map_err(|e| vec![self.scrub(redact, &e)])?;
        let dir = self.deps.config_dir.clone();
        let d = domain.to_owned();
        let loaded = blocking(move || {
            write(&dir)?;
            lar_config::load_plugin(&dir, &d).map_err(|e| e.to_string())
        })
        .await?
        .map_err(|e| vec![self.scrub(redact, &e)])?;
        match self
            .deps
            .supervisor
            .apply(Self::plugin(domain)?, loaded)
            .await
        {
            Ok(()) => Ok(SaveOutcome::Applied),
            Err(msg) => Ok(SaveOutcome::AppliedButSetupFailed(self.scrub(redact, &msg))),
        }
    }

    #[allow(clippy::unused_self)]
    fn scrub(&self, extra: &Redactor, msg: &str) -> String {
        extra.apply(msg)
    }

    fn scrub_all(&self, extra: &Redactor, msgs: Vec<String>) -> Vec<String> {
        msgs.iter().map(|m| self.scrub(extra, m)).collect()
    }

    fn hub_error(&self, e: &DispatchError) -> HubError {
        // Plugins scrub their own secrets from their errors.
        let msg = e.to_string();
        match e {
            DispatchError::UnknownAction(_)
            | DispatchError::NoTarget(_)
            | DispatchError::UnknownEntity(_)
            | DispatchError::NotSupported { .. }
            | DispatchError::Plugin(PluginError::BadData(_)) => HubError::BadRequest(msg),
            _ => HubError::Failed(msg),
        }
    }
}

/// Runs blocking disk work off the runtime thread.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Vec<String>> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| vec![format!("internal error: {e}")])
}

fn run_error(e: &RunError) -> HubError {
    match e {
        RunError::UnknownAutomation(_) | RunError::UnknownScript(_) => {
            HubError::NotFound(e.to_string())
        }
        RunError::AlreadyRunning(_) => HubError::Conflict(e.to_string()),
    }
}

/// The names of the schema's `writeOnly` properties: the secret fields.
fn secret_fields(schema: &Value) -> Vec<String> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|props| {
            props
                .iter()
                .filter(|(_, p)| p.get("writeOnly").and_then(Value::as_bool) == Some(true))
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn required_fields(schema: &Value) -> Vec<String> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The name `render_ui_plugin_file` gives a secret field in `secrets.yaml`.
fn secret_name(domain: &str, field: &str) -> String {
    format!("{domain}_{field}")
}

/// Whether `secrets.yaml` defines `name`. Asks the loader, so the rules stay in one place.
fn secret_exists(dir: &Path, domain: &str, name: &str) -> bool {
    lar_config::load_plugin_text(dir, domain, &format!("x: !secret {name}")).is_ok()
}

/// Splits one `key: value` line of a UI-written file. Keys are plain or JSON strings.
fn split_line(line: &str) -> Option<(String, &str)> {
    let line = line.trim_end();
    if line.is_empty() || line.starts_with('#') || line.starts_with(char::is_whitespace) {
        return None;
    }
    if line.starts_with('"') {
        let mut it = serde_json::Deserializer::from_str(line).into_iter::<String>();
        let key = it.next()?.ok()?;
        let rest = line[it.byte_offset()..].trim_start().strip_prefix(':')?;
        Some((key, rest.trim()))
    } else {
        let (k, v) = line.split_once(':')?;
        Some((k.trim().to_owned(), v.trim()))
    }
}

/// The view of a UI-owned file. Values come straight from the text, with `!secret` references
/// left alone, so a secret's value is never read here.
fn ui_view(dir: &Path, domain: &str, text: &str, secret_fields: &[String]) -> PluginFileView {
    let mut values = Map::new();
    let mut secrets_set = Vec::new();
    for (key, raw) in text.lines().filter_map(split_line) {
        let is_secret = secret_fields.contains(&key);
        if let Some(name) = raw.strip_prefix("!secret") {
            if is_secret && secret_exists(dir, domain, name.trim()) {
                secrets_set.push(key);
            }
        } else if is_secret {
            // Typed in by hand as plain text: it counts as set, but is never shown.
            if !raw.is_empty() && raw != "null" {
                secrets_set.push(key);
            }
        } else {
            let value = if raw.is_empty() {
                Value::Null
            } else {
                serde_json::from_str(raw)
                    .unwrap_or_else(|_| Value::String(raw.trim_matches(['"', '\'']).to_owned()))
            };
            values.insert(key, value);
        }
    }
    PluginFileView::UiOwned {
        values,
        secrets_set,
    }
}

/// Everything a form save needs, worked out before anything is written.
struct FormPlan {
    /// The UI-owned file text, with `!secret` lines.
    text: String,
    /// New secrets to store, as (`secrets.yaml` name, value).
    secrets: Vec<(String, String)>,
    /// The new settings, with the new secret values in place.
    config: PluginConfig,
    /// Scrubs the new secret values from messages.
    redact: Redactor,
}

/// Splits the values, builds the file text and checks it with the loader. Writes nothing.
fn plan_form(
    dir: &Path,
    domain: &str,
    mut values: Map<String, Value>,
    secret_fields: &[String],
    required: &[String],
) -> Result<FormPlan, Vec<String>> {
    match lar_config::plugin_file(dir, domain) {
        Ok(PluginFile::HandWritten) => return Err(vec![HAND_WRITTEN.to_owned()]),
        Ok(_) => {}
        Err(e) => return Err(vec![format!("cannot read the plugin file: {e}")]),
    }
    let mut errors = Vec::new();
    let mut fresh: Vec<(String, String)> = Vec::new(); // (field, value)
    let mut kept: Vec<String> = Vec::new();
    for field in secret_fields {
        match values.remove(field) {
            Some(Value::String(s)) if !s.is_empty() => fresh.push((field.clone(), s)),
            None | Some(Value::Null | Value::String(_)) => {
                if secret_exists(dir, domain, &secret_name(domain, field)) {
                    kept.push(field.clone());
                } else if required.contains(field) {
                    errors.push(format!("`{field}` is required"));
                }
            }
            Some(_) => errors.push(format!("`{field}` must be text")),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    values.retain(|_, v| !v.is_null());

    // The real file only has placeholders for secrets; `render` writes `!secret` for them.
    let mut file_map = values.clone();
    let mut all_secret: Vec<String> = kept.clone();
    for (field, _) in &fresh {
        all_secret.push(field.clone());
    }
    for field in &all_secret {
        file_map.insert(field.clone(), Value::Null);
    }
    let text = render_ui_plugin_file(domain, &file_map, &all_secret);

    // The check text has the new values inline, so nothing has to be saved to try them.
    let mut check_map = values;
    for field in &kept {
        check_map.insert(field.clone(), Value::Null);
    }
    for (field, value) in &fresh {
        check_map.insert(field.clone(), Value::String(value.clone()));
    }
    let check_text = render_ui_plugin_file(domain, &check_map, &kept);
    let redact = Redactor::new(fresh.iter().map(|(_, v)| v.clone()).collect());
    let mut config = lar_config::load_plugin_text(dir, domain, &check_text).map_err(|e| {
        e.0.iter()
            .map(|err| redact.apply(&err.to_string()))
            .collect::<Vec<_>>()
    })?;
    config.redact.extend(fresh.iter().map(|(_, v)| v.clone()));
    Ok(FormPlan {
        text,
        secrets: fresh
            .into_iter()
            .map(|(f, v)| (secret_name(domain, &f), v))
            .collect(),
        config,
        redact,
    })
}

#[async_trait]
impl Hub for LarHub {
    fn history(&self) -> Option<Arc<dyn lar_history::HistoryReader>> {
        self.deps.history.clone()
    }

    fn states(&self) -> Arc<dyn StateReader> {
        Arc::clone(&self.deps.states)
    }

    fn plugins(&self) -> Vec<PluginInfo> {
        let health = self.deps.supervisor.health();
        plugins::compiled_in()
            .iter()
            .map(|&domain| {
                let configured = matches!(
                    lar_config::plugin_file(&self.deps.config_dir, domain),
                    Ok(PluginFile::UiOwned | PluginFile::HandWritten)
                );
                PluginInfo {
                    domain: domain.to_owned(),
                    configured,
                    health: health
                        .iter()
                        .find(|(d, _)| *d == domain)
                        .map(|(_, h)| h.clone()),
                    entities: self
                        .deps
                        .supervisor
                        .entities_of(domain)
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                    actions: self.deps.registry.actions_of(domain),
                }
            })
            .collect()
    }

    fn automations(&self) -> Vec<AutomationInfo> {
        self.deps.runner.automations()
    }

    async fn runs(&self, automation: &str) -> Vec<RunRecord> {
        self.deps.runner.recent_runs(automation).await
    }

    fn live_run(&self, automation: &str) -> Option<lar_api::LiveRun> {
        let r = self.deps.runner.live_run(automation)?;
        Some(lar_api::LiveRun {
            automation: r.automation,
            alias: r.alias,
            trigger: r.trigger,
            started: r.started,
            steps: r.steps,
            running: r
                .running
                .into_iter()
                .map(|s| (s.path, s.kind, s.started))
                .collect(),
        })
    }

    async fn run_automation(&self, id: &str) -> Result<RunRecord, HubError> {
        match self.deps.runner.run_now(id).await {
            Ok(record) => Ok((*record).clone()),
            Err(e) => Err(run_error(&e)),
        }
    }

    async fn call(&self, call: ActionCall) -> Result<Value, HubError> {
        if call.domain == "script" {
            let fields = match call.data {
                Value::Object(map) => map,
                Value::Null => Map::new(),
                _ => {
                    return Err(HubError::BadRequest(
                        "script fields must be an object".into(),
                    ));
                }
            };
            let record = self
                .deps
                .runner
                .run_script(&call.name, fields)
                .await
                .map_err(|e| run_error(&e))?;
            return serde_json::to_value(&*record).map_err(|e| HubError::Failed(e.to_string()));
        }
        self.deps
            .registry
            .call(call)
            .await
            .map_err(|e| self.hub_error(&e))
    }

    fn plugin_form(&self, domain: &str) -> Option<PluginForm> {
        let plugin = plugins::new_plugin(domain)?;
        let schema = plugin.config_schema().as_value().clone();
        let dir = &self.deps.config_dir;
        let file = match lar_config::plugin_file(dir, domain) {
            Ok(PluginFile::Missing) => PluginFileView::Missing,
            Ok(kind) => {
                match std::fs::read_to_string(dir.join("plugins").join(format!("{domain}.yaml"))) {
                    Ok(text) if kind == PluginFile::UiOwned => {
                        ui_view(dir, domain, &text, &secret_fields(&schema))
                    }
                    Ok(text) => PluginFileView::HandWritten { text },
                    Err(e) => {
                        warn!(plugin = domain, "cannot read the plugin file: {e}");
                        PluginFileView::Missing
                    }
                }
            }
            Err(e) => {
                warn!(plugin = domain, "cannot read the plugin file: {e}");
                PluginFileView::Missing
            }
        };
        Some(PluginForm {
            domain: domain.to_owned(),
            schema,
            file,
        })
    }

    async fn save_plugin_form(
        &self,
        domain: &str,
        values: Map<String, Value>,
    ) -> Result<SaveOutcome, Vec<String>> {
        let schema = Self::plugin(domain)?.config_schema().as_value().clone();
        let (secret_fields, required) = (secret_fields(&schema), required_fields(&schema));
        let (dir, d) = (self.deps.config_dir.clone(), domain.to_owned());
        let plan = blocking(move || plan_form(&dir, &d, values, &secret_fields, &required))
            .await?
            .map_err(|errs| self.scrub_all(&Redactor::default(), errs))?;
        let FormPlan {
            text,
            secrets,
            config,
            redact,
        } = plan;
        let d = domain.to_owned();
        self.validate_write_apply(domain, &config, &redact, move |dir| {
            lar_config::set_secrets(dir, &secrets).map_err(|e| e.to_string())?;
            lar_config::write_plugin_file(dir, &d, &text).map_err(|e| e.to_string())
        })
        .await
    }

    async fn save_plugin_text(&self, domain: &str, text: &str) -> Result<SaveOutcome, Vec<String>> {
        Self::plugin(domain)?;
        let (dir, d, t) = (
            self.deps.config_dir.clone(),
            domain.to_owned(),
            text.to_owned(),
        );
        let config = blocking(move || lar_config::load_plugin_text(&dir, &d, &t))
            .await?
            .map_err(|e| {
                let msgs = e.0.iter().map(ToString::to_string).collect();
                self.scrub_all(&Redactor::default(), msgs)
            })?;
        let (d, t) = (domain.to_owned(), text.to_owned());
        self.validate_write_apply(domain, &config, &Redactor::default(), move |dir| {
            lar_config::write_plugin_file(dir, &d, &t).map_err(|e| e.to_string())
        })
        .await
    }
}

#[cfg(all(test, feature = "pushover"))]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use lar_automation::RunnerDeps;
    use lar_config::{Mode, Script, Step, StepKind};
    use lar_core::{Bus, FakeClock, Kv, MemoryKv, StateMachine, SupervisorDeps};
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::*;

    struct Rig {
        hub: LarHub,
        dir: tempfile::TempDir,
        cloud: mock_cloud::MockCloud,
    }

    fn call_step(action: &str, data: Value) -> Step {
        Step {
            alias: None,
            enabled: true,
            continue_on_error: false,
            kind: StepKind::Call {
                action: action.into(),
                target: vec![],
                data: data.as_object().cloned().unwrap_or_default(),
                response_variable: None,
            },
        }
    }

    async fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let cloud = mock_cloud::start("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let clock = FakeClock::new("2026-11-07T20:00:00Z".parse().unwrap());
        let bus = Bus::new();
        let states = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
        let kv: Arc<dyn Kv> = Arc::new(MemoryKv::default());
        let cancel = CancellationToken::new();
        let http = lar_core::http::client(&lar_core::http::HttpOptions::default()).unwrap();
        let (supervisor, registry) = Supervisor::start(
            vec![],
            SupervisorDeps {
                states: Arc::clone(&states),
                bus: bus.clone(),
                clock: clock.clone(),
                http,
                cancel: cancel.clone(),
                kv: Arc::clone(&kv),
            },
        )
        .await;
        let script = Script {
            id: "x".into(),
            alias: None,
            description: None,
            fields: BTreeMap::new(),
            sequence: vec![call_step(
                "notify.pushover",
                json!({"message": "from script"}),
            )],
            mode: Mode::Single,
            max: None,
        };
        let runner = Runner::start(
            vec![],
            vec![script],
            RunnerDeps {
                clock,
                tz: jiff::tz::TimeZone::UTC,
                states: Arc::clone(&states) as Arc<dyn StateReader>,
                bus,
                dispatcher: Arc::clone(&registry) as Arc<dyn ActionDispatcher>,
                kv,
                location: None,
                catch_up: Duration::from_secs(60),
                redact: Redactor::default(),
                cancel,
            },
        )
        .await
        .unwrap();
        let hub = LarHub::new(LarHubDeps {
            states: states as Arc<dyn StateReader>,
            supervisor,
            registry,
            runner,
            config_dir: dir.path().to_path_buf(),
            history: None,
        });
        Rig { hub, dir, cloud }
    }

    impl Rig {
        fn values(&self, token: &str, user: &str) -> Map<String, Value> {
            let base = format!("http://{}/pushover", self.cloud.addr);
            json!({"token": token, "user": user, "api_base": base, "sound": "magic"})
                .as_object()
                .unwrap()
                .clone()
        }

        fn read(&self, rel: &str) -> Option<String> {
            std::fs::read_to_string(self.dir.path().join(rel)).ok()
        }

        async fn notify(&self, msg: &str) -> Result<Value, HubError> {
            self.hub
                .call(ActionCall {
                    domain: "notify".into(),
                    name: "pushover".into(),
                    target: vec![],
                    data: json!({"message": msg}),
                })
                .await
        }
    }

    #[tokio::test]
    async fn first_form_save_creates_ui_file_and_private_secrets() {
        let r = rig().await;
        let out = r
            .hub
            .save_plugin_form("pushover", r.values("tok-1", "user-1"))
            .await;
        assert_eq!(out.unwrap(), SaveOutcome::Applied);
        let file = r.read("plugins/pushover.yaml").unwrap();
        assert!(file.starts_with(lar_config::UI_HEADER), "{file}");
        assert!(file.contains("token: !secret pushover_token"), "{file}");
        assert!(file.contains("sound: \"magic\""), "{file}");
        assert!(
            !file.contains("tok-1") && !file.contains("user-1"),
            "{file}"
        );
        let secrets = r.read("secrets.yaml").unwrap();
        assert!(secrets.contains("pushover_token: \"tok-1\""), "{secrets}");
        assert!(secrets.contains("pushover_user: \"user-1\""), "{secrets}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(r.dir.path().join("secrets.yaml"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[tokio::test]
    async fn empty_secret_keeps_the_old_one_and_the_new_config_is_live() {
        let r = rig().await;
        r.hub
            .save_plugin_form("pushover", r.values("tok-1", "user-1"))
            .await
            .unwrap();
        r.notify("one").await.unwrap();
        let first = r.cloud.pushover.messages();
        assert_eq!(first[0]["token"], "tok-1");
        assert_eq!(first[0]["user"], "user-1");

        // Token left empty, user changed: the token survives, the user is new, and the running
        // plugin is the new instance.
        let mut v = r.values("", "user-2");
        v.insert("sound".into(), json!("siren"));
        assert_eq!(
            r.hub.save_plugin_form("pushover", v).await.unwrap(),
            SaveOutcome::Applied
        );
        let secrets = r.read("secrets.yaml").unwrap();
        assert!(secrets.contains("pushover_token: \"tok-1\""), "{secrets}");
        assert!(secrets.contains("pushover_user: \"user-2\""), "{secrets}");
        r.notify("two").await.unwrap();
        let msgs = r.cloud.pushover.messages();
        assert_eq!(msgs[1]["token"], "tok-1");
        assert_eq!(msgs[1]["user"], "user-2");
        assert_eq!(msgs[1]["sound"], "siren");
    }

    #[tokio::test]
    async fn invalid_value_gives_errors_and_leaves_files_untouched() {
        let r = rig().await;
        r.hub
            .save_plugin_form("pushover", r.values("tok-1", "user-1"))
            .await
            .unwrap();
        let (file, secrets) = (r.read("plugins/pushover.yaml"), r.read("secrets.yaml"));
        let mut bad = r.values("tok-NEW", "user-NEW");
        bad.insert("bogus".into(), json!(1));
        let errs = r.hub.save_plugin_form("pushover", bad).await.unwrap_err();
        assert!(!errs.is_empty());
        assert!(errs.iter().all(|e| !e.contains("tok-NEW")), "{errs:?}");
        assert_eq!(r.read("plugins/pushover.yaml"), file);
        assert_eq!(r.read("secrets.yaml"), secrets);
    }

    #[tokio::test]
    async fn a_required_secret_that_was_never_set_is_an_error() {
        let r = rig().await;
        let errs = r
            .hub
            .save_plugin_form("pushover", r.values("", "user-1"))
            .await
            .unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("`token` is required")),
            "{errs:?}"
        );
        assert!(r.read("plugins/pushover.yaml").is_none());
        assert!(r.read("secrets.yaml").is_none());
    }

    #[tokio::test]
    async fn hand_written_file_is_refused_by_the_form_and_accepted_as_text() {
        let r = rig().await;
        let base = format!("http://{}/pushover", r.cloud.addr);
        let text = format!("token: abc\nuser: def\napi_base: {base}\n");
        std::fs::create_dir_all(r.dir.path().join("plugins")).unwrap();
        std::fs::write(r.dir.path().join("plugins/pushover.yaml"), &text).unwrap();

        assert!(matches!(
            r.hub.plugin_form("pushover").unwrap().file,
            PluginFileView::HandWritten { text: ref t } if *t == text
        ));
        let errs = r
            .hub
            .save_plugin_form("pushover", r.values("t", "u"))
            .await
            .unwrap_err();
        assert_eq!(errs, vec![HAND_WRITTEN.to_owned()]);
        assert_eq!(r.read("plugins/pushover.yaml").unwrap(), text);

        let edited = format!("{text}sound: pushover\n");
        assert_eq!(
            r.hub.save_plugin_text("pushover", &edited).await.unwrap(),
            SaveOutcome::Applied
        );
        assert_eq!(r.read("plugins/pushover.yaml").unwrap(), edited);
        r.notify("hi").await.unwrap();
        assert_eq!(r.cloud.pushover.messages()[0]["token"], "abc");

        // Broken text is refused and the file stays.
        let errs = r
            .hub
            .save_plugin_text("pushover", "token: [\n")
            .await
            .unwrap_err();
        assert!(!errs.is_empty());
        assert_eq!(r.read("plugins/pushover.yaml").unwrap(), edited);
    }

    #[tokio::test]
    async fn script_calls_go_to_the_runner() {
        let r = rig().await;
        r.hub
            .save_plugin_form("pushover", r.values("tok-1", "user-1"))
            .await
            .unwrap();
        let rec = r
            .hub
            .call(ActionCall {
                domain: "script".into(),
                name: "x".into(),
                target: vec![],
                data: Value::Null,
            })
            .await
            .unwrap();
        assert_eq!(rec["automation"], "script.x");
        assert_eq!(rec["outcome"]["kind"], "ok");
        assert_eq!(r.cloud.pushover.messages()[0]["message"], "from script");
        let err = r
            .hub
            .call(ActionCall {
                domain: "script".into(),
                name: "nope".into(),
                target: vec![],
                data: Value::Null,
            })
            .await
            .unwrap_err();
        assert!(matches!(err, HubError::NotFound(_)), "{err:?}");
    }

    #[tokio::test]
    async fn errors_map_to_the_right_hub_errors() {
        let r = rig().await;
        let unknown = ActionCall {
            domain: "no".into(),
            name: "such".into(),
            target: vec![],
            data: json!({}),
        };
        assert!(matches!(
            r.hub.call(unknown).await,
            Err(HubError::BadRequest(_))
        ));
        assert!(matches!(
            r.hub.run_automation("nope").await,
            Err(HubError::NotFound(_))
        ));
        r.hub
            .save_plugin_form("pushover", r.values("tok-1", "user-1"))
            .await
            .unwrap();
        let bad = ActionCall {
            domain: "notify".into(),
            name: "pushover".into(),
            target: vec![],
            data: json!({"message": ""}),
        };
        assert!(matches!(
            r.hub.call(bad).await,
            Err(HubError::BadRequest(_))
        ));
        assert!(r.hub.plugin_form("no_such_plugin").is_none());
        let info = r.hub.plugins();
        let p = info.iter().find(|p| p.domain == "pushover").unwrap();
        assert!(p.configured);
        assert_eq!(p.actions, vec!["notify.pushover".to_owned()]);
        assert_eq!(p.health, Some(lar_plugin_api::Health::Ok));
    }

    #[tokio::test]
    async fn plugin_form_never_contains_a_secret_value() {
        let r = rig().await;
        assert_eq!(
            r.hub.plugin_form("pushover").unwrap().file,
            PluginFileView::Missing
        );
        r.hub
            .save_plugin_form("pushover", r.values("tok-SECRET", "user-SECRET"))
            .await
            .unwrap();
        let form = r.hub.plugin_form("pushover").unwrap();
        let shown = format!("{form:?}");
        assert!(!shown.contains("SECRET"), "{shown}");
        match form.file {
            PluginFileView::UiOwned {
                values,
                secrets_set,
            } => {
                assert_eq!(secrets_set, vec!["token".to_owned(), "user".to_owned()]);
                assert_eq!(values["sound"], json!("magic"));
                assert!(!values.contains_key("token") && !values.contains_key("user"));
            }
            other => panic!("expected a UI-owned file, got {other:?}"),
        }
    }
}
