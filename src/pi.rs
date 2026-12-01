use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::agent::{invalid, valid_id};
use crate::sample::{Agent, Catalog, Choice, Model};

const MARKER: &str = "// Managed by rdd integrate pi\n";
const EXTENSION: &str = include_str!("../integrations/pi.ts");
const LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

pub enum Action {
    Enable,
    Status,
    Disable,
}

pub fn integrate(action: Action, directory: Option<PathBuf>) -> io::Result<i32> {
    let directory = agent_dir(directory)?;
    let path = directory.join("extensions").join("rdd.ts");
    let installed = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {
            let mut prefix = vec![0; MARKER.len()];
            let owned =
                File::open(&path)?.read_exact(&mut prefix).is_ok() && prefix == MARKER.as_bytes();
            if !owned {
                return Err(invalid(format!("{} is owned outside RDD", path.display())));
            }
            true
        }
        Ok(_) => return Err(invalid(format!("{} is not a regular file", path.display()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let installed = match action {
        Action::Enable => {
            let program = env::current_exe()?;
            let profile = directory.join("rdd.json");
            let config = serde_json::json!({
                "program": program.to_str().ok_or_else(|| invalid("RDD executable path must be Unicode for Pi"))?,
                "profile": profile.to_str().ok_or_else(|| invalid("Pi profile path must be Unicode"))?,
            });
            let extension = EXTENSION.replacen(
                "const installation = { program: \"\", profile: \"\" };",
                &format!("const installation = {config};"),
                1,
            );
            let contents = format!("{MARKER}{extension}");
            let parent = path.parent().unwrap();
            fs::create_dir_all(parent)?;
            let mut file = tempfile::Builder::new()
                .prefix(".rdd-")
                .tempfile_in(parent)?;
            file.write_all(contents.as_bytes())?;
            if installed {
                file.persist(&path)?;
            } else {
                file.persist_noclobber(&path)?;
            }
            true
        }
        Action::Status => installed,
        Action::Disable => {
            if installed {
                fs::remove_file(&path)?;
            }
            false
        }
    };
    println!(
        "Pi request sampling {} at {}",
        if installed {
            "installed"
        } else {
            "not installed"
        },
        path.display(),
    );
    Ok(0)
}

fn agent_dir(explicit: Option<PathBuf>) -> io::Result<PathBuf> {
    let home = || env::home_dir().ok_or_else(|| invalid("cannot find the home directory"));
    let directory = match explicit.or_else(|| {
        env::var_os("PI_CODING_AGENT_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }) {
        Some(path) => match path.strip_prefix("~") {
            Ok(relative) => home()?.join(relative),
            Err(_) => path,
        },
        None => home()?.join(".pi").join("agent"),
    };
    if !directory.is_absolute() {
        return Err(invalid("use an absolute Pi agent directory"));
    }
    Ok(directory)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Profile {
    models: Vec<Preference>,
    min_interval_seconds: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    provider: String,
    model: String,
    efforts: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Snapshot {
    current: Candidate,
    models: Vec<Candidate>,
    elapsed_seconds: Option<f64>,
}

#[derive(Deserialize)]
struct Candidate {
    provider: String,
    model: String,
    efforts: Vec<String>,
}

impl Candidate {
    fn model(mut self, efforts: Option<&[String]>) -> io::Result<Model> {
        if !valid_id(&self.provider) || !valid_id(&self.model) {
            return Err(invalid("Pi sent an invalid provider or model identifier"));
        }
        if let Some(efforts) = efforts {
            if efforts.is_empty() || efforts.iter().any(|effort| !self.efforts.contains(effort)) {
                return Err(invalid(format!(
                    "unavailable effort for {}/{}",
                    self.provider, self.model
                )));
            }
            self.efforts.retain(|effort| efforts.contains(effort));
        }
        let levels = LEVELS
            .iter()
            .filter(|level| self.efforts.iter().any(|effort| effort == **level))
            .map(|level| Choice::named(level))
            .collect::<Vec<_>>();
        if levels.is_empty() {
            return Err(invalid(format!(
                "no supported effort for {}/{}",
                self.provider, self.model
            )));
        }
        Ok(Model {
            provider: Some(self.provider),
            choice: Some(Choice::named(&self.model)),
            default_effort: None,
            efforts: levels,
        })
    }
}

impl Snapshot {
    fn catalog(self, profile: &Profile) -> io::Result<Catalog> {
        let models = if profile.models.is_empty() {
            vec![self.current.model(None)?]
        } else {
            let mut models = Vec::new();
            let mut available = self.models;
            for candidate in &profile.models {
                let index = available
                    .iter()
                    .position(|model| {
                        model.provider == candidate.provider && model.model == candidate.model
                    })
                    .ok_or_else(|| {
                        invalid(format!(
                            "unavailable or duplicate Pi model {}/{}",
                            candidate.provider, candidate.model
                        ))
                    })?;
                models.push(
                    available
                        .swap_remove(index)
                        .model(candidate.efforts.as_deref())?,
                );
            }
            models.sort_unstable_by(|left, right| {
                (&left.provider, &left.choice.as_ref().unwrap().id)
                    .cmp(&(&right.provider, &right.choice.as_ref().unwrap().id))
            });
            models
        };
        Ok(Catalog {
            source: "pi",
            agents: vec![Agent {
                harness: None,
                source: "pi",
                models,
            }],
        })
    }
}

pub fn draw(path: &Path) -> io::Result<i32> {
    let profile: Profile = match File::open(path) {
        Ok(file) => decode(file, 64 * 1024, "Pi profile")?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Profile::default(),
        Err(error) => return Err(error),
    };
    let snapshot: Snapshot = decode(io::stdin().lock(), 1024 * 1024, "Pi catalog")?;
    let mut output = io::stdout().lock();
    if snapshot
        .elapsed_seconds
        .is_some_and(|elapsed| elapsed < f64::from(profile.min_interval_seconds))
    {
        writeln!(output, "null")?;
    } else {
        let catalog = snapshot.catalog(&profile)?;
        let draw = catalog
            .sample(crate::entropy::random_seed()?)
            .ok_or_else(|| invalid("no eligible Pi configurations"))?;
        serde_json::to_writer(&mut output, &draw.record())?;
        writeln!(output)?;
    }
    output.flush()?;
    Ok(0)
}

fn decode<T: serde::de::DeserializeOwned>(
    input: impl Read,
    limit: u64,
    name: &str,
) -> io::Result<T> {
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid(format!("{name} is too large")));
    }
    serde_json::from_slice(&bytes).map_err(|error| invalid(format!("invalid {name}: {error}")))
}
