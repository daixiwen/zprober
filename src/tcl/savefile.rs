// module for save files handling

use molt::{ContextID, Exception, Interp, MoltResult, Value, check_args, molt_err, molt_ok};
use normalize_path::NormalizePath;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::{
    cell::RefCell,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// structure that holds an absolute path to a file, but that can be serialized
/// and deserialized as a relative path vs the save file
#[derive(Clone)]
pub struct RelPathBuf {
    path: PathBuf,
}

/// configuration for the serializer/deserializer
struct RelPathConfig {
    store_as_relative: bool,
    reference: PathBuf,
}

impl RelPathConfig {
    pub fn new<T: ?Sized + AsRef<OsStr>>(store_as_relative: bool, reference: &T) -> Self {
        Self {
            store_as_relative,
            reference: PathBuf::from(reference),
        }
    }
}

thread_local! {
    static CONFIG: RefCell<RelPathConfig> = RefCell::new(RelPathConfig::new(true, "."));
}

fn with_config<T>(config: RelPathConfig, f: impl FnOnce() -> T) -> T {
    let old = CONFIG.with(|b| b.replace(config));
    let out = f();
    CONFIG.with(|b| *b.borrow_mut() = old);
    out
}

impl Serialize for RelPathBuf {
    /// when serializing, we check the current configuration for the relative option, and if yes
    /// store the path relatively to the reference path
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        CONFIG
            .with(|c| {
                let config = &c.borrow();
                if config.store_as_relative {
                    pathdiff::diff_paths(&self.path, &config.reference)
                } else {
                    Some(self.path.clone())
                }
            })
            .unwrap_or_else(|| self.path.clone())
            .into_os_string()
            .into_string()
            .map_err(|e| serde::ser::Error::custom(e.to_string_lossy()))?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RelPathBuf {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let relpath = PathBuf::from(String::deserialize(deserializer)?);
        let path = CONFIG
            .with(|c| c.borrow().reference.join(relpath))
            .normalize();
        Ok(RelPathBuf { path })
    }
}

impl RelPathBuf {
    pub fn new<T: AsRef<Path>>(path: T) -> Self {
        RelPathBuf {
            path: path.as_ref().to_owned(),
        }
    }
    pub fn get_path(&self) -> &PathBuf {
        &self.path
    }
}

impl From<RelPathBuf> for PathBuf {
    fn from(value: RelPathBuf) -> Self {
        value.get_path().to_owned()
    }
}

/// Describes a vhdl file or group of files
#[derive(serde::Deserialize, serde::Serialize, Clone)]
pub enum FileGroupSource {
    VhdlLs(RelPathBuf),
}

/// part of the data saved in a project file
#[derive(Default, Serialize, Deserialize)]
pub struct SaveFile {
    pub sources: Vec<FileGroupSource>,
    pub project_probes: crate::probes::entity::Entity,
}

impl SaveFile {
    pub fn from_file<T: AsRef<Path>>(store_as_relative: bool, path: T) -> Result<Self, String> {
        let file = File::open(&path).map_err(|e| {
            format!(
                "Error while opening file '{}': {}",
                path.as_ref().to_string_lossy(),
                e
            )
        })?;
        let reader = BufReader::new(file);
        let config = match path.as_ref().parent() {
            Some(parent_path) => RelPathConfig::new(store_as_relative, parent_path),
            None => {
                tracing::event!(
                    tracing::Level::WARN,
                    "could not find parent path for {}. File loading may fail if it contains relative paths",
                    path.as_ref().to_string_lossy()
                );
                RelPathConfig::new(false, path.as_ref())
            }
        };

        with_config(config, || {
            serde_json::from_reader(reader).map_err(|e| {
                format!(
                    "Error while reading file '{}': {}",
                    path.as_ref().to_string_lossy(),
                    e
                )
            })
        })
    }

    pub fn to_file<T: AsRef<Path>>(&self, store_as_relative: bool, path: T) -> Result<(), String> {
        let file = File::create(&path).map_err(|e| {
            format!(
                "Error while creating file '{}': {}",
                path.as_ref().to_string_lossy(),
                e
            )
        })?;
        let writer = BufWriter::new(file);
        let config = match path.as_ref().parent() {
            Some(parent_path) => RelPathConfig::new(store_as_relative, parent_path),
            None =>
            // for some reason we can't find the parent path. Must store everything as absolute paths
            {
                RelPathConfig::new(false, path.as_ref())
            }
        };

        with_config(config, || {
            serde_json::to_writer_pretty(writer, &self).map_err(|e| {
                format!(
                    "Error while writing file '{}: {}",
                    path.as_ref().to_string_lossy(),
                    e
                )
            })
        })
    }
}

/// install custom TCL commands from this file
pub fn install_tcl(interpreter: &mut molt::Interp, data_id: molt::ContextID) {
    interpreter.add_context_command("load_project", cmd_load_project, data_id);
    interpreter.add_context_command("save_project", cmd_save_project, data_id);
}

/// load a new project
fn cmd_load_project(interp: &mut Interp, context_id: ContextID, argv: &[Value]) -> MoltResult {
    let tracing_span = tracing::span!(tracing::Level::DEBUG, "tcl command load_project");
    let _enter = tracing_span.enter();

    check_args(1, argv, 2, 2, "filename")?;

    let tcl_data: &mut super::data::Data = interp.context(context_id);
    let filepath = PathBuf::from(&argv[1].to_string());
    let filename = filepath.to_string_lossy();

    tracing::event!(tracing::Level::DEBUG, "opening file {}", &filename);

    match SaveFile::from_file(true, &filepath) {
        Err(error) => {
            tracing::event!(tracing::Level::ERROR, error);
            molt_err!(error)
        }
        Ok(loaded_file) => {
            let sources = loaded_file.sources.clone();
            tcl_data.save_file = loaded_file;
            tracing::event!(tracing::Level::INFO, "loaded file {}", &filename);

            // import all files
            for filegroup in sources {
                super::project::import_file(tcl_data, &filegroup)
                    .map_err(|e| Exception::molt_err(Value::from(e)))?;
            }

            // recreate hierarchy
            super::project::recreate_hierarchy(tcl_data, "")
                .map_err(|e| Exception::molt_err(Value::from(e)))?;

            tcl_data.send_update_savefile_path(Some(filepath));
            molt_ok!()
        }
    }
}

/// save the project
fn cmd_save_project(interp: &mut Interp, context_id: ContextID, argv: &[Value]) -> MoltResult {
    let tracing_span = tracing::span!(tracing::Level::DEBUG, "tcl command save_project");
    let _enter = tracing_span.enter();

    check_args(1, argv, 2, 2, "filename")?;

    let tcl_data: &mut super::data::Data = interp.context(context_id);
    let filepath = PathBuf::from(&argv[1].to_string());
    let filename = filepath.to_string_lossy();

    tracing::event!(tracing::Level::DEBUG, "saving into file {}", &filename);

    match tcl_data.save_file.to_file(true, &filepath) {
        Err(error) => {
            tracing::event!(tracing::Level::ERROR, error);
            molt_err!(error)
        }
        Ok(_) => {
            tracing::event!(tracing::Level::INFO, "saved into file {}", &filename);
            tcl_data.send_update_savefile_path(Some(filepath));
            molt_ok!()
        }
    }
}
