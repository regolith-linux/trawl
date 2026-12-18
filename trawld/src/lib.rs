mod common;
pub mod input;
pub mod log;
pub mod parser;
pub mod snapshot;
pub mod tests;
mod xrm;

use common::trim_str;
use log::Logger;
use parser::CliArgs;
use snapshot::{Restored, Snapshot};
use std::{
    collections::HashMap,
    error::Error,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};
use zbus::{connection, fdo, interface, Connection, SignalContext};

/// Stores and manages the resources
#[derive(Debug, PartialEq, Eq)]
pub struct ResourceManager {
    resources: HashMap<String, String>,
    preprocessor: String,
    logger: Logger,
    args: CliArgs,
}

impl ResourceManager {
    /// Create new ResourceManager object from CliArgs
    pub fn from_args(args: &CliArgs) -> ResourceManager {
        let command = match &args.cpp {
            Some(cmd) => cmd.clone(),
            _ => String::from("/usr/bin/cpp"),
        };
        let resources = HashMap::new();
        let preprocessor = command;
        let logger = Logger::from(args);
        ResourceManager {
            resources,
            preprocessor,
            logger,
            args: args.clone(),
        }
    }

    /// Initialize ResourceManager fields based on the values in args
    pub fn init(&mut self) {
        self.logger.info("Initializing Daemon...");
        let filename = match &self.args.load {
            Some(file) => file,
            None => match &self.args.filename {
                Some(x) => x,
                None => return,
            },
        };
        self.load_from_file(
            &filename.clone(),
            self.args.nocpp,
            &self.preprocessor.clone(),
            &[],
        );
    }

    /// Runs the config daemon, keeping the resources in memory only
    pub async fn run_server(self) -> zbus::Result<Connection> {
        self.serve(None).await
    }

    /// Runs the config daemon and keeps a snapshot of the resources in `dir`
    /// (trawld uses [`snapshot::runtime_dir`]), so a daemon restarted on the
    /// same session bus gets them back. The resources saved on this bus are
    /// restored before the startup file (if any) is loaded, and both happen
    /// before the bus name is requested, so the first client already sees
    /// them. Only the instance that owns the name saves the resources.
    pub async fn run_server_with_snapshot(self, dir: PathBuf) -> zbus::Result<Connection> {
        self.serve(Some(dir)).await
    }

    async fn serve(mut self, snapshot_dir: Option<PathBuf>) -> zbus::Result<Connection> {
        let conn = connection::Builder::session()?.build().await?;
        let snapshot = match snapshot_dir {
            Some(dir) => {
                let bus_id = fdo::DBusProxy::new(&conn).await?.get_id().await?;
                self.restore(dir, bus_id.as_str())
            }
            None => None,
        };
        let save_now = snapshot.is_some();
        self.init();
        let service = Trawl {
            preprocessor: self.preprocessor.clone(),
            manager: Arc::new(Mutex::new(self)),
            snapshot,
        };
        conn.object_server()
            .at("/org/regolith/Trawl", service)
            .await?;
        conn.request_name("org.regolith.Trawl").await?;
        if save_now {
            // Replaces a snapshot of another bus or a damaged one, and keeps
            // what the startup file added
            conn.object_server()
                .interface::<_, Trawl>("/org/regolith/Trawl")
                .await?
                .get()
                .await
                .change(|_| true);
        }
        Ok(conn)
    }

    /// Restores the resources saved in `dir` on the bus with `bus_id`.
    /// Returns where to save them, or None if they can only be kept in memory.
    fn restore(&mut self, dir: PathBuf, bus_id: &str) -> Option<Snapshot> {
        let snapshot = match Snapshot::in_dir(dir, bus_id) {
            Ok(snapshot) => snapshot,
            Err(e) => {
                self.logger.error(&e);
                return None;
            }
        };
        match snapshot.restore() {
            Ok(Restored::Resources(resources)) => {
                self.logger.info(&format!(
                    "restored {} resources from {}",
                    resources.len(),
                    snapshot.dir().display()
                ));
                self.resources = resources;
            }
            Ok(Restored::OtherBus) => self.logger.info(&format!(
                "discarding the resources in {} saved on another session bus",
                snapshot.dir().display()
            )),
            Ok(Restored::Nothing) => (),
            Err(e) => self.logger.error(&format!("{e}; starting without resources")),
        }
        Some(snapshot)
    }

    /// Returns the content of the file after preprocessing
    fn get_preprocessed_file(
        &mut self,
        file_path: &str,
        nocpp: bool,
        cpp: &str,
        cpp_args: &[String],
    ) -> Result<String, Box<dyn Error>> {
        self.logger
            .info(&format!("{cpp} {cpp_args:?} < {file_path}"));
        let read = input::read_file(file_path, nocpp, cpp, cpp_args)?;
        self.log_diagnostics(file_path, &read.diagnostics);
        Ok(read.text)
    }

    fn log_diagnostics(&self, file_path: &str, diagnostics: &str) {
        if !diagnostics.trim().is_empty() {
            self.logger.warn(&format!(
                "preprocessor output for {file_path}:\n{diagnostics}"
            ));
        }
    }

    /// Checks if a given key is a valid resource specification and
    /// returns it normalized
    fn check_valid_key(&self, key: &str) -> Option<String> {
        let spec = xrm::normalize_spec(key);
        if spec.is_none() {
            self.logger.warn(&format!("{key} is not a valid key"));
        }
        spec
    }

    /// Parse the 'config_str' string into key value pairs. Like xrdb, the
    /// last entry for a specification wins.
    fn parse_config(&self, config_str: &str) -> HashMap<String, String> {
        let mut parsed_resources = HashMap::new();
        for (k, v) in xrm::parse(config_str) {
            // Skip line if key is not a valid resource specification
            if let Some(spec) = self.check_valid_key(&k) {
                merge_resource(&mut parsed_resources, spec, v);
            }
        }
        parsed_resources
    }

    /// Adds the resources in `config_str` that aren't defined yet
    fn apply_load(&mut self, config_str: &str) {
        let parsed_resources = self.parse_config(config_str);
        self.logger
            .info(&format!("parsed_resources: {:#?}", parsed_resources));
        for (k, v) in parsed_resources {
            if xrm::find_spec(&self.resources, &k).is_none() {
                self.resources.insert(k, v);
            }
        }
        self.logger.info(&format!(
            "Updated resources after loading: \n {:#?}",
            &self.resources
        ))
    }

    /// Adds the resources in `config_str`, replacing existing values
    fn apply_merge(&mut self, config_str: &str) {
        let parsed_resources = self.parse_config(config_str);
        self.logger
            .info(&format!("parsed_resources: {:#?}", parsed_resources));
        for (k, v) in parsed_resources {
            merge_resource(&mut self.resources, k, v);
        }
        self.logger.info(&format!(
            "Updated resources after merging: \n {:#?}",
            &self.resources
        ))
    }

    /// Loads resources from the file. Doesn't override existing resources.
    fn load_from_file(&mut self, file: &str, nocpp: bool, cpp: &str, args: &[String]) {
        match self.get_preprocessed_file(file, nocpp, cpp, args) {
            Ok(conf) => self.apply_load(&conf),
            Err(e) => self.logger.from_error(e),
        }
    }

    /// Merges resources from the file with the loaded resources. Overrides
    /// value if key already presen in resources.
    #[cfg_attr(not(test), allow(dead_code))]
    fn merge_from_file(&mut self, file: &str, nocpp: bool, cpp: &str, args: &[String]) {
        match self.get_preprocessed_file(file, nocpp, cpp, args) {
            Ok(conf) => self.apply_merge(&conf),
            Err(e) => self.logger.from_error(e),
        }
    }

    /// removes all resources
    pub fn handle_remove_all(&mut self) {
        self.resources.clear();
    }

    /// removes single resource
    pub fn handle_remove_one(&mut self, key: &str) -> Option<(String, String)> {
        self.resources.remove_entry(key)
    }

    /// Returns all the matching
    pub fn query(&self, q: &str) -> String {
        let query_trimmed = trim_str(q);
        let mut matches: Vec<_> = self
            .resources
            .iter()
            .filter(|(k, _)| k.contains(query_trimmed))
            .collect();
        // Like `xrdb -query`: sorted, one line per entry, values escaped
        matches.sort();
        let query_result: String = matches
            .iter()
            .map(|(x, v)| format!("{}:\t{}\n", x, xrm::escape_value(v)))
            .collect();
        self.logger.info(&format!(
            "Following resources match the query '{query_trimmed}'\
                                  : {query_result}"
        ));
        query_result
    }

    /// Get the resource value, or "" if it is not found
    pub fn get_resource(&self, key: &str) -> String {
        self.lookup_resource(key).1
    }

    /// Look the resource up like Xlib, matching pattern entries. Returns
    /// whether it was found, and its value: unlike `get_resource`, tells a
    /// resource with an empty value from a missing one.
    pub fn lookup_resource(&self, key: &str) -> (bool, String) {
        let key_trimmed = trim_str(key);
        let found = self
            .resources
            .get(key_trimmed)
            .or_else(|| xrm::lookup(&self.resources, key_trimmed));
        let value = found.cloned().unwrap_or_default();
        self.logger
            .info(&format!("value of key {key_trimmed} is {value}"));
        (found.is_some(), value)
    }

    /// Sets a resource; returns true if anything changed
    fn handle_set(&mut self, key: &str, val: &str) -> bool {
        let key_normalized = normalize_key(key);
        let val_trimmed = common::trim_str(val);
        // Do not add key-value pair if key exists and current value is
        // same as the value to be inserted
        if let Some(k) = xrm::find_spec(&self.resources, &key_normalized) {
            if self.resources[k] == val {
                return false;
            }
        }
        merge_resource(
            &mut self.resources,
            key_normalized,
            String::from(val_trimmed),
        );
        true
    }

    /// Adds a resource unless defined; returns true if anything changed
    fn handle_add(&mut self, key: &str, val: &str) -> bool {
        let key_normalized = normalize_key(key);
        let val_trimmed = trim_str(val);
        // Do not add key value pair if key already defined
        if xrm::find_spec(&self.resources, &key_normalized).is_some() {
            return false;
        }
        self.resources
            .insert(key_normalized, String::from(val_trimmed));
        true
    }
}

/// Splits the argument string of the `LoadCpp` and `MergeCpp` methods.
fn split_legacy_args(args: &str) -> Vec<String> {
    args.split_whitespace().map(String::from).collect()
}

/// Load or merge
#[derive(Clone, Copy)]
enum Mode {
    Load,
    Merge,
}

/// The D-Bus object. Every method takes `&self`: the object lock is shared,
/// and the resources are behind a mutex that is only held for in-memory work.
/// Reading input (which can block for any time) happens on a blocking task
/// without the mutex, so a stuck input never delays other callers.
pub struct Trawl {
    manager: Arc<Mutex<ResourceManager>>,
    preprocessor: String,
    snapshot: Option<Snapshot>,
}

impl Trawl {
    fn manager(&self) -> MutexGuard<'_, ResourceManager> {
        self.manager.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Runs `change`, which returns whether it changed the resources, and
    /// saves them before the lock is released: the saved resources follow
    /// the order of the changes, and a call is answered only once its change
    /// is saved. If saving fails, the change is kept all the same.
    fn change(&self, change: impl FnOnce(&mut ResourceManager) -> bool) -> bool {
        let mut manager = self.manager();
        let changed = change(&mut manager);
        if changed {
            if let Some(snapshot) = &self.snapshot {
                if let Err(e) = snapshot.save(&manager.resources) {
                    manager.logger.error(&e);
                }
            }
        }
        changed
    }

    async fn emit_resources_changed(&self, ctxt: &SignalContext<'_>) {
        if let Err(e) = self.resources_changed(ctxt).await {
            self.manager().logger.error(&format!("{e}"));
        }
    }

    fn apply(&self, mode: Mode, text: &str) {
        self.change(|manager| {
            match mode {
                Mode::Load => manager.apply_load(text),
                Mode::Merge => manager.apply_merge(text),
            }
            true
        });
    }

    async fn from_file(
        &self,
        ctxt: &SignalContext<'_>,
        mode: Mode,
        path: &str,
        nocpp: bool,
        cpp: &str,
        args: Vec<String>,
    ) -> fdo::Result<()> {
        let (path, cpp) = (path.to_owned(), cpp.to_owned());
        let task_path = path.clone();
        let read =
            tokio::task::spawn_blocking(move || input::read_file(&task_path, nocpp, &cpp, &args))
                .await
                .map_err(|e| fdo::Error::Failed(format!("reading '{path}' failed: {e}")))?;
        match read {
            Ok(read) => {
                self.manager().log_diagnostics(&path, &read.diagnostics);
                self.apply(mode, &read.text);
                self.emit_resources_changed(ctxt).await;
                Ok(())
            }
            Err(e) => {
                self.manager().logger.error(&e);
                Err(fdo::Error::Failed(e))
            }
        }
    }
}

#[interface(name = "org.regolith.trawl1")]
impl Trawl {
    /// DBus Interface to load resources from file
    async fn load(
        &self,
        #[zbus(signal_context)] ctxt: SignalContext<'_>,
        path: &str,
        nocpp: bool,
    ) -> fdo::Result<()> {
        let cpp = self.preprocessor.clone();
        self.from_file(&ctxt, Mode::Load, path, nocpp, &cpp, Vec::new())
            .await
    }

    /// DBus Interface to merge resources from file
    async fn merge(
        &self,
        #[zbus(signal_context)] ctxt: SignalContext<'_>,
        path: &str,
        nocpp: bool,
    ) -> fdo::Result<()> {
        let cpp = self.preprocessor.clone();
        self.from_file(&ctxt, Mode::Merge, path, nocpp, &cpp, Vec::new())
            .await
    }

    /// DBus Interface to load resources from file using custom preprocessor.
    /// `args` is split on whitespace, so an argument can't contain a space;
    /// use `LoadCppArgv` instead.
    async fn load_cpp(
        &self,
        #[zbus(signal_context)] ctxt: SignalContext<'_>,
        path: &str,
        cpp: &str,
        args: &str,
    ) -> fdo::Result<()> {
        self.from_file(&ctxt, Mode::Load, path, false, cpp, split_legacy_args(args))
            .await
    }

    /// DBus Interface to merge resources from file using custom preprocessor.
    /// `args` is split on whitespace, so an argument can't contain a space;
    /// use `MergeCppArgv` instead.
    async fn merge_cpp(
        &self,
        #[zbus(signal_context)] ctxt: SignalContext<'_>,
        path: &str,
        cpp: &str,
        args: &str,
    ) -> fdo::Result<()> {
        self.from_file(
            &ctxt,
            Mode::Merge,
            path,
            false,
            cpp,
            split_legacy_args(args),
        )
        .await
    }

    /// DBus Interface to load resources from file using custom preprocessor.
    /// Each element of `args` is passed to the preprocessor as one argument.
    async fn load_cpp_argv(
        &self,
        #[zbus(signal_context)] ctxt: SignalContext<'_>,
        path: &str,
        cpp: &str,
        args: Vec<String>,
    ) -> fdo::Result<()> {
        self.from_file(&ctxt, Mode::Load, path, false, cpp, args)
            .await
    }

    /// DBus Interface to merge resources from file using custom preprocessor.
    /// Each element of `args` is passed to the preprocessor as one argument.
    async fn merge_cpp_argv(
        &self,
        #[zbus(signal_context)] ctxt: SignalContext<'_>,
        path: &str,
        cpp: &str,
        args: Vec<String>,
    ) -> fdo::Result<()> {
        self.from_file(&ctxt, Mode::Merge, path, false, cpp, args)
            .await
    }

    /// Loads resources from text the caller already read (and preprocessed).
    /// Doesn't override existing resources.
    async fn load_text(&self, #[zbus(signal_context)] ctxt: SignalContext<'_>, text: &str) {
        self.apply(Mode::Load, text);
        self.emit_resources_changed(&ctxt).await;
    }

    /// Merges resources from text the caller already read (and preprocessed).
    async fn merge_text(&self, #[zbus(signal_context)] ctxt: SignalContext<'_>, text: &str) {
        self.apply(Mode::Merge, text);
        self.emit_resources_changed(&ctxt).await;
    }

    /// Returns all the matching
    fn query(&self, q: &str) -> String {
        self.manager().query(q)
    }

    /// Get the resource value
    fn get_resource(&self, key: &str) -> String {
        self.manager().get_resource(key)
    }

    /// Look the resource up: whether it was found, and its value
    fn lookup_resource(&self, key: &str) -> (bool, String) {
        self.manager().lookup_resource(key)
    }

    /// DBus interface to set the value of a resource. Overwrites exiting value.
    /// # Emits
    /// **resources_changed**: This signal indicated the change
    /// in'resources' property value
    async fn set_resource(
        &self,
        #[zbus(signal_context)] ctxt: SignalContext<'_>,
        key: String,
        val: String,
    ) {
        let changed = self.change(|manager| manager.handle_set(&key, &val));
        if changed {
            self.emit_resources_changed(&ctxt).await;
        }
    }

    /// DBus interface to add a new resource. Doesn't overwrite exiting
    /// values in case of conflicts
    async fn add_resource(
        &self,
        #[zbus(signal_context)] ctxt: SignalContext<'_>,
        key: String,
        val: String,
    ) {
        let changed = self.change(|manager| manager.handle_add(&key, &val));
        if changed {
            self.emit_resources_changed(&ctxt).await;
        }
    }

    /// Dbus interface to remove all entries from config manager
    async fn remove_all(&self, #[zbus(signal_context)] ctxt: SignalContext<'_>) {
        let changed = self.change(|manager| {
            let n = manager.resources.len();
            manager.handle_remove_all();
            manager.logger.warn("All resources cleared");
            n > 0
        });
        if changed {
            self.emit_resources_changed(&ctxt).await;
        }
    }

    /// Dbus interface to remove single entry from config manager
    async fn remove_one(&self, #[zbus(signal_context)] ctxt: SignalContext<'_>, key: &str) {
        let changed = self.change(|manager| {
            let key_normalized = normalize_key(key);
            let removed = xrm::find_spec(&manager.resources, &key_normalized)
                .cloned()
                .and_then(|k| manager.handle_remove_one(&k));
            if let Some(pair) = &removed {
                manager.logger.warn(&format!("Resource cleared {:?}", pair));
            }
            removed.is_some()
        });
        if changed {
            self.emit_resources_changed(&ctxt).await;
        }
    }

    /// DBus interface for getting resources values
    #[zbus(property)]
    fn resources(&self) -> HashMap<String, String> {
        self.manager().resources.clone()
    }
}

/// Resource name given over D-Bus, as stored: trimmed, and normalized if it
/// is a valid resource specification
fn normalize_key(key: &str) -> String {
    let key_trimmed = trim_str(key);
    xrm::normalize_spec(key_trimmed).unwrap_or_else(|| key_trimmed.to_string())
}

/// Inserts a resource, replacing the entry with the same specification
fn merge_resource(resources: &mut HashMap<String, String>, key: String, value: String) {
    if let Some(old_key) = xrm::find_spec(resources, &key).cloned() {
        resources.remove(&old_key);
    }
    resources.insert(key, value);
}
