//! The command line: what `rusty` accepts and its help.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::{pair, BOOTSTRAP, DEFAULT_IDLE_MINUTES};

#[derive(Debug)]
pub struct Arguments {
    pub command: CommandName,
}

#[derive(Debug)]
pub enum CommandName {
    Help(String),
    Dev(DevOptions),
    /// `rusty dev start`: the options, checked, and the arguments that name them.
    DevStart(DevOptions, Vec<OsString>),
    /// `rusty dev stop --project <p> [--instance <name>]`.
    DevStop(PathBuf, Option<String>),
    /// `rusty dev stop <id|port>`: a session in the machine registry.
    DevStopTarget(String),
    DevList {
        json: bool,
        all: bool,
    },
    DevKeep {
        target: String,
        keep: bool,
    },
    DevPrune,
    DevStatus(PathBuf, Option<String>),
    Demo(DemoOptions),
    Build(BuildOptions),
    Install(InstallOptions),
    Update(UpdateOptions),
    Status(StatusOptions),
    PackContent(PackContentOptions),
    InspectContent(PathBuf),
    UnpackContent {
        container: PathBuf,
        output: PathBuf,
    },
    AssetCheck(PathBuf),
    AssetLighten(LightenOptions),
    AssetCubeObjects(CubeObjectsOptions),
    CheckProduct(PathBuf),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DemoOptions {
    pub name: Option<String>,
    /// A published pair to run on instead of the newest.
    pub pair: Option<String>,
    /// The checkout's demo even when it changed after the pair was built.
    pub here: bool,
    /// Passed on to the pair's `rusty dev`.
    pub dev: Vec<String>,
}

/// `rusty asset cube-objects`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CubeObjectsOptions {
    pub files: Vec<PathBuf>,
    /// Where the packed files go; none only checks.
    pub out: Option<PathBuf>,
}

/// `rusty asset lighten`: what `FoliageMeshRequest` asks, of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct LightenOptions {
    pub mesh: PathBuf,
    pub output: PathBuf,
    pub leaf_slots: Vec<u16>,
    pub leaves: f32,
    pub branches: f32,
    pub cover: f32,
}

#[derive(Debug)]
pub struct PackContentOptions {
    pub directory: PathBuf,
    pub output: PathBuf,
    pub compress: bool,
}

#[derive(Debug)]
pub struct DevOptions {
    pub project: PathBuf,
    pub runtime: Option<PathBuf>,
    pub engine_source: Option<PathBuf>,
    pub bind_host: Option<String>,
    pub port: Option<u16>,
    pub live_debug: bool,
    pub headless: bool,
    /// `stream` or `window`, for this launch (`RustyEngineProductRenderOutput`).
    pub output: Option<String>,
    /// `stream`, `device-optional` or `device-required`
    /// (`RustyEngineProductAudioOutput`).
    pub audio_output: Option<String>,
    /// `chromium` or `servo` draws the window's UI page, for this launch
    /// (the host's `--window-ui`, over the manifest's `renderer.windowUi`).
    pub window_ui: Option<String>,
    /// Chromium switches for the window's UI page, `name[=value]`.
    pub cef_switches: Vec<String>,
    /// Servo preferences for the window's UI page, `name=value`.
    pub servo_preferences: Vec<String>,
    /// The Chromium executable `--headless` opens.
    pub chromium: Option<PathBuf>,
    /// Where the host writes its NDJSON diagnostics.
    pub diagnostics_log: Option<PathBuf>,
    /// The folder the session is recorded in.
    pub record: Option<PathBuf>,
    /// The folder of a recorded session to play again.
    pub replay: Option<PathBuf>,
    /// `max` or a multiple of the recorded speed.
    pub replay_rate: Option<String>,
    /// Run as the background session `rusty dev start` launched.
    pub session: bool,
    /// Who or what the session is for, shown by `rusty dev list`.
    pub label: Option<String>,
    /// Keep the session: idle expiry never stops it.
    pub keep: bool,
    /// Minutes unused before the session stops itself; 0 never.
    pub idle_timeout: Option<u64>,
    /// Another concurrent session of the same project, with its own lock.
    pub instance: Option<String>,
    /// Accept a fixed --port inside the machine's ephemeral range.
    pub allow_ephemeral_port: bool,
}

#[derive(Debug)]
pub struct BuildOptions {
    pub project: PathBuf,
    pub engine_source: Option<PathBuf>,
    pub aot: bool,
    /// Release directory for the packed Product.
    pub pack: Option<PathBuf>,
    /// Release directory for the packed Product with its host, runtime,
    /// tools and launcher.
    pub release: Option<PathBuf>,
    /// The runtime pack a release takes its host from, instead of the pin's.
    pub runtime: Option<PathBuf>,
    /// Store files zstd shrinks enough compressed in the packed Product.
    pub compress: bool,
    /// Folder for the product's browser page.
    pub web: Option<PathBuf>,
    /// A playtest page: debug commands and containers from its site.
    pub live_debug: bool,
}

#[derive(Debug)]
pub struct InstallOptions {
    pub project: Option<PathBuf>,
    pub archive: Option<PathBuf>,
    pub verified_sha256: Option<String>,
}

#[derive(Debug)]
pub struct UpdateOptions {
    pub project: Option<PathBuf>,
    pub to: Option<String>,
    pub check: bool,
}

#[derive(Debug)]
pub struct StatusOptions {
    pub project: Option<PathBuf>,
}

impl Arguments {
    pub fn parse(values: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut values = values.into_iter();
        let command = match values.next() {
            None => return Ok(Self::help(usage())),
            Some(command) => command,
        };
        let rest: Vec<String> = values.collect();
        let help = |text: fn() -> String| {
            rest.iter()
                .any(|value| value == "--help" || value == "-h")
                .then(|| Self::help(text()))
        };
        let command = match command.as_str() {
            "help" | "--help" | "-h" => return Ok(Self::help(usage())),
            "dev" => match help(dev_usage) {
                Some(help) => return Ok(help),
                None => match rest.first().map(String::as_str) {
                    Some("start") => {
                        let options = parse_dev(rest[1..].to_vec())?;
                        // The session runs the project chosen here.
                        let arguments = naming_project(&rest[1..], Some(&options.project));
                        CommandName::DevStart(options, arguments)
                    }
                    Some("stop") => match &rest[1..] {
                        [target] if !target.starts_with('-') => {
                            CommandName::DevStopTarget(target.clone())
                        }
                        values => {
                            let (project, instance) = parse_session_project(values, "stop")?;
                            CommandName::DevStop(project, instance)
                        }
                    },
                    Some("list") => match rest[1..]
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .as_slice()
                    {
                        [] => CommandName::DevList {
                            json: false,
                            all: false,
                        },
                        ["--json"] => CommandName::DevList {
                            json: true,
                            all: false,
                        },
                        ["--all"] => CommandName::DevList {
                            json: false,
                            all: true,
                        },
                        ["--json", "--all"] | ["--all", "--json"] => CommandName::DevList {
                            json: true,
                            all: true,
                        },
                        _ => {
                            return Err(unknown_argument(
                                "dev list",
                                &rest[1..].join(" "),
                                dev_usage,
                            ))
                        }
                    },
                    Some("keep") => match &rest[1..] {
                        [target] => CommandName::DevKeep {
                            target: target.clone(),
                            keep: true,
                        },
                        [target, flag] if flag == "--off" => CommandName::DevKeep {
                            target: target.clone(),
                            keep: false,
                        },
                        _ => {
                            return Err(format!(
                            "RUSTY_DEV_ARGUMENT: rusty dev keep needs `<id|port> [--off]`\n\n{}",
                            dev_usage()
                        ))
                        }
                    },
                    Some("prune") if rest.len() == 1 => CommandName::DevPrune,
                    Some("status") => {
                        let (project, instance) = parse_session_project(&rest[1..], "status")?;
                        CommandName::DevStatus(project, instance)
                    }
                    _ => CommandName::Dev(parse_dev(rest)?),
                },
            },
            "demo" => match help(demo_usage) {
                Some(help) => return Ok(help),
                None => CommandName::Demo(parse_demo(rest)?),
            },
            "build" => match help(build_usage) {
                Some(help) => return Ok(help),
                None => CommandName::Build(parse_build(rest)?),
            },
            "install" => match help(install_usage) {
                Some(help) => return Ok(help),
                None => CommandName::Install(parse_install(rest)?),
            },
            "update" => match help(update_usage) {
                Some(help) => return Ok(help),
                None => CommandName::Update(parse_update(rest)?),
            },
            "status" => match help(status_usage) {
                Some(help) => return Ok(help),
                None => CommandName::Status(parse_status(rest, "status", status_usage)?),
            },
            "asset" => match help(asset_usage) {
                Some(help) => return Ok(help),
                None => match rest.as_slice() {
                    [check, path] if check == "check" => {
                        CommandName::AssetCheck(PathBuf::from(path))
                    }
                    [lighten, rest @ ..] if lighten == "lighten" => {
                        CommandName::AssetLighten(parse_lighten(rest.to_vec())?)
                    }
                    [objects, rest @ ..] if objects == "cube-objects" => {
                        CommandName::AssetCubeObjects(parse_cube_objects(rest.to_vec())?)
                    }
                    _ => {
                        return Err(format!(
                            "RUSTY_ARGUMENT: rusty asset needs `check <file.glb>`, `lighten <mesh>` or `cube-objects <file.json>`\n\n{}",
                            asset_usage()
                        ))
                    }
                },
            },
            "pack-content" => match help(pack_content_usage) {
                Some(help) => return Ok(help),
                None => CommandName::PackContent(parse_pack_content(rest)?),
            },
            "inspect-content" => match help(inspect_content_usage) {
                Some(help) => return Ok(help),
                None => match rest.as_slice() {
                    [path] if !path.starts_with('-') => {
                        CommandName::InspectContent(PathBuf::from(path))
                    }
                    _ => {
                        return Err(format!(
                            "RUSTY_ARGUMENT: rusty inspect-content needs one container file\n\n{}",
                            inspect_content_usage()
                        ))
                    }
                },
            },
            "unpack-content" => match help(unpack_content_usage) {
                Some(help) => return Ok(help),
                None => parse_unpack_content(rest)?,
            },
            "check-product" => match help(check_product_usage) {
                Some(help) => return Ok(help),
                None => match rest.as_slice() {
                    [path] if !path.starts_with('-') => {
                        CommandName::CheckProduct(PathBuf::from(path))
                    }
                    _ => {
                        return Err(format!(
                            "RUSTY_ARGUMENT: rusty check-product needs one product.json\n\n{}",
                            check_product_usage()
                        ))
                    }
                },
            },
            other => {
                return Err(format!(
                    "RUSTY_ARGUMENT: unknown command `{other}`\n\n{}",
                    usage()
                ))
            }
        };
        Ok(Self { command })
    }

    const fn help(text: String) -> Self {
        Self {
            command: CommandName::Help(text),
        }
    }
}

pub fn parse_dev(values: Vec<String>) -> Result<DevOptions, String> {
    let mut values = values.into_iter();
    let mut project = None;
    let mut runtime = None;
    let mut engine_source = None;
    let mut bind_host = None;
    let mut port = None;
    let mut live_debug = false;
    let mut headless = false;
    let mut output = None;
    let mut audio_output = None;
    let mut window_ui = None;
    let mut cef_switches = Vec::new();
    let mut servo_preferences = Vec::new();
    let mut chromium = None;
    let mut diagnostics_log = None;
    let mut record = None;
    let mut replay = None;
    let mut replay_rate = None;
    let mut session = false;
    let mut label = None;
    let mut keep = false;
    let mut idle_timeout = None;
    let mut instance = None;
    let mut allow_ephemeral_port = false;
    while let Some(value) = values.next() {
        match value.as_str() {
            "--project" => project = Some(PathBuf::from(required_value(&mut values, "--project")?)),
            "--runtime" => runtime = Some(PathBuf::from(required_value(&mut values, "--runtime")?)),
            "--engine-source" => {
                engine_source = Some(PathBuf::from(required_value(
                    &mut values,
                    "--engine-source",
                )?))
            }
            "--bind-host" => {
                let value = required_value(&mut values, "--bind-host")?;
                value
                    .parse::<std::net::Ipv4Addr>()
                    .map_err(|_| "RUSTY_DEV_ARGUMENT: --bind-host must be an IPv4 address")?;
                bind_host = Some(value);
            }
            "--port" => {
                port = Some(
                    required_value(&mut values, "--port")?
                        .parse()
                        .map_err(|_| "RUSTY_DEV_ARGUMENT: --port must be a u16")?,
                )
            }
            "--live-debug" => live_debug = true,
            "--headless" => headless = true,
            "--output" => {
                let value = required_value(&mut values, "--output")?;
                if !matches!(value.as_str(), "stream" | "window") {
                    return Err("RUSTY_DEV_ARGUMENT: --output must be stream or window".to_owned());
                }
                output = Some(value);
            }
            "--audio-output" => {
                let value = required_value(&mut values, "--audio-output")?;
                if !matches!(
                    value.as_str(),
                    "stream" | "device-optional" | "device-required"
                ) {
                    return Err(
                        "RUSTY_DEV_ARGUMENT: --audio-output must be stream, device-optional or device-required"
                            .to_owned(),
                    );
                }
                audio_output = Some(value);
            }
            "--window-ui" => {
                let value = required_value(&mut values, "--window-ui")?;
                if !matches!(value.as_str(), "chromium" | "servo") {
                    return Err(
                        "RUSTY_DEV_ARGUMENT: --window-ui must be chromium or servo".to_owned()
                    );
                }
                window_ui = Some(value);
            }
            "--cef-switch" => cef_switches.push(required_value(&mut values, "--cef-switch")?),
            "--servo-pref" => {
                let value = required_value(&mut values, "--servo-pref")?;
                if !value.contains('=') {
                    return Err("RUSTY_DEV_ARGUMENT: --servo-pref must be name=value".to_owned());
                }
                servo_preferences.push(value);
            }
            "--chromium" => {
                chromium = Some(PathBuf::from(required_value(&mut values, "--chromium")?))
            }
            "--diagnostics-log" => {
                diagnostics_log = Some(PathBuf::from(required_value(
                    &mut values,
                    "--diagnostics-log",
                )?))
            }
            "--record" => record = Some(PathBuf::from(required_value(&mut values, "--record")?)),
            "--replay" => replay = Some(PathBuf::from(required_value(&mut values, "--replay")?)),
            "--replay-rate" => {
                let value = required_value(&mut values, "--replay-rate")?;
                if value != "max" && !value.parse::<f64>().is_ok_and(|rate| rate >= 0.0) {
                    return Err(
                        "RUSTY_DEV_ARGUMENT: --replay-rate must be max or a number that is not negative"
                            .to_owned(),
                    );
                }
                replay_rate = Some(value);
            }
            "--session" => session = true,
            "--label" => label = Some(required_value(&mut values, "--label")?),
            "--keep" => keep = true,
            "--instance" => {
                instance = Some(instance_name(required_value(&mut values, "--instance")?)?)
            }
            "--allow-ephemeral-port" => allow_ephemeral_port = true,
            "--idle-timeout" => {
                idle_timeout = Some(
                    required_value(&mut values, "--idle-timeout")?
                        .parse()
                        .map_err(|_| "RUSTY_DEV_ARGUMENT: --idle-timeout must be whole minutes")?,
                )
            }
            _ => return Err(unknown_argument("dev", &value, dev_usage)),
        }
    }
    if runtime.is_some() && engine_source.is_some() {
        return Err(
            "RUSTY_DEV_ARGUMENT: --runtime and --engine-source are mutually exclusive".to_owned(),
        );
    }
    if record.is_some() && replay.is_some() {
        return Err("RUSTY_DEV_ARGUMENT: --record and --replay are two different runs".to_owned());
    }
    if chromium.is_some() && !headless {
        return Err("RUSTY_DEV_ARGUMENT: --chromium selects the --headless browser".to_owned());
    }
    let project = selected_project(project, "rusty dev")?;
    Ok(DevOptions {
        project,
        runtime,
        engine_source,
        bind_host,
        port,
        live_debug,
        headless,
        output,
        audio_output,
        window_ui,
        cef_switches,
        servo_preferences,
        chromium,
        diagnostics_log,
        record,
        replay,
        replay_rate,
        session,
        label,
        keep,
        idle_timeout,
        instance,
        allow_ephemeral_port,
    })
}

/// The explicit `--project`, else the default the repository around the
/// current directory names with `<RustyEngineProject>`.
fn parse_demo(values: Vec<String>) -> Result<DemoOptions, String> {
    let mut options = DemoOptions::default();
    let mut values = values.into_iter().peekable();
    options.name = values.next_if(|value| !value.starts_with('-'));
    while let Some(value) = values.next() {
        if value == "--pair" {
            options.pair = Some(required_value(&mut values, "--pair")?);
        } else if value == "--here" {
            options.here = true;
        } else {
            options.dev.push(value);
        }
    }
    if options.name.is_none()
        && !(options.dev.is_empty() && options.pair.is_none() && !options.here)
    {
        return Err(format!(
            "RUSTY_ARGUMENT: rusty demo needs the demo's name before its options\n\n{}",
            demo_usage()
        ));
    }
    Ok(options)
}

fn selected_project(project: Option<PathBuf>, command: &str) -> Result<PathBuf, String> {
    if let Some(project) = project {
        return Ok(project);
    }
    configured_project()?.ok_or_else(|| {
        format!(
            "RUSTY_ARGUMENT: {command} needs --project <product.csproj>, or a default named by \
             <{element}>path/to/Product.csproj</{element}> in the repository's {file}",
            element = pair::PROJECT_ELEMENT,
            file = pair::PIN_FILE,
        )
    })
}

/// The value `flag` has in options not parsed yet: the last one given, which
/// is the one parsing them keeps.
pub fn given_value<'a>(options: &'a [String], flag: &str) -> Option<&'a String> {
    let at = options.iter().rposition(|value| value == flag)?;
    options.get(at + 1)
}

/// The options as given, naming `project` when they name none: the `rusty`
/// that gets them need not look for the repository's default.
pub fn naming_project(options: &[String], project: Option<&Path>) -> Vec<OsString> {
    let named = options.iter().any(|value| value == "--project");
    project
        .filter(|_| !named)
        .into_iter()
        .flat_map(|project| [OsString::from("--project"), project.into()])
        .chain(options.iter().map(OsString::from))
        .collect()
}

pub fn configured_project() -> Result<Option<PathBuf>, String> {
    let directory =
        env::current_dir().map_err(|error| format!("RUSTY_PATH: no current directory: {error}"))?;
    pair::default_project(&directory)
}

fn parse_session_project(
    values: &[String],
    command: &str,
) -> Result<(PathBuf, Option<String>), String> {
    let refused = || {
        format!(
            "RUSTY_DEV_ARGUMENT: rusty dev {command} needs `[--project <ordinary-product.csproj>] [--instance <name>]`\n\n{}",
            dev_usage()
        )
    };
    let mut project = None;
    let mut instance = None;
    let mut values = values.iter().cloned();
    while let Some(value) = values.next() {
        match value.as_str() {
            "--project" => project = Some(PathBuf::from(values.next().ok_or_else(refused)?)),
            "--instance" => instance = Some(instance_name(values.next().ok_or_else(refused)?)?),
            _ => return Err(refused()),
        }
    }
    Ok((
        selected_project(project, &format!("rusty dev {command}"))?,
        instance,
    ))
}

/// An instance name keys a lock directory: letters, digits, `.`, `_`, `-`.
fn instance_name(value: String) -> Result<String, String> {
    let valid = !value.is_empty()
        && value.len() <= 64
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        });
    if valid {
        Ok(value)
    } else {
        Err(
            "RUSTY_DEV_ARGUMENT: --instance must be 1 to 64 letters, digits, `.`, `_` or `-`"
                .to_owned(),
        )
    }
}

fn parse_build(values: Vec<String>) -> Result<BuildOptions, String> {
    let mut values = values.into_iter();
    let mut project = None;
    let mut engine_source = None;
    let mut aot = false;
    let mut pack = None;
    let mut release = None;
    let mut runtime = None;
    let mut compress = false;
    let mut web = None;
    let mut live_debug = false;
    while let Some(value) = values.next() {
        match value.as_str() {
            "--project" => project = Some(PathBuf::from(required_value(&mut values, "--project")?)),
            "--release" => release = Some(PathBuf::from(required_value(&mut values, "--release")?)),
            "--web" => web = Some(PathBuf::from(required_value(&mut values, "--web")?)),
            "--live-debug" => live_debug = true,
            "--runtime" => runtime = Some(PathBuf::from(required_value(&mut values, "--runtime")?)),
            "--engine-source" => {
                engine_source = Some(PathBuf::from(required_value(
                    &mut values,
                    "--engine-source",
                )?))
            }
            "--aot" => aot = true,
            "--pack" => pack = Some(PathBuf::from(required_value(&mut values, "--pack")?)),
            "--compress" => compress = true,
            _ => return Err(unknown_argument("build", &value, build_usage)),
        }
    }
    if pack.is_some() && release.is_some() {
        return Err(
            "RUSTY_ARGUMENT: --pack and --release each write a release; choose one".to_owned(),
        );
    }
    if web.is_some() && (aot || pack.is_some() || release.is_some() || engine_source.is_some()) {
        return Err(
            "RUSTY_ARGUMENT: --web builds a browser page from the pinned pair's web pack; it takes no --aot, --pack, --release or --engine-source"
                .to_owned(),
        );
    }
    if live_debug && web.is_none() {
        return Err("RUSTY_ARGUMENT: --live-debug applies to --web".to_owned());
    }
    if compress && pack.is_none() && release.is_none() {
        return Err("RUSTY_ARGUMENT: --compress applies to --pack or --release".to_owned());
    }
    if runtime.is_some() && (release.is_none() || engine_source.is_some()) {
        return Err(
            "RUSTY_ARGUMENT: --runtime selects a release's runtime pack; it needs --release and no --engine-source"
                .to_owned(),
        );
    }
    Ok(BuildOptions {
        project: selected_project(project, "rusty build")?,
        engine_source,
        aot,
        pack,
        release,
        runtime,
        compress,
        web,
        live_debug,
    })
}

fn parse_lighten(values: Vec<String>) -> Result<LightenOptions, String> {
    let mut values = values.into_iter();
    let (mut mesh, mut output, mut leaf_slots) = (None, None, Vec::new());
    // As `FoliageMeshRequest.Middle`.
    let (mut leaves, mut branches, mut cover) = (1.0, 0.2, 0.0);
    while let Some(value) = values.next() {
        let share = |values: &mut std::vec::IntoIter<String>| {
            let text = required_value(values, &value)?;
            (text.parse().ok())
                .filter(|share| (0.0..=1.0).contains(share))
                .ok_or_else(|| {
                    format!("RUSTY_ARGUMENT: {value} is a share from 0 to 1, not `{text}`")
                })
        };
        match value.as_str() {
            "--output" => output = Some(PathBuf::from(required_value(&mut values, "--output")?)),
            "--leaf-slot" => {
                let text = required_value(&mut values, "--leaf-slot")?;
                leaf_slots.push(text.parse().map_err(|_| {
                    format!("RUSTY_ARGUMENT: --leaf-slot is a material slot's number, not `{text}`")
                })?);
            }
            "--leaves" => leaves = share(&mut values)?,
            "--branches" => branches = share(&mut values)?,
            "--cover" => cover = share(&mut values)?,
            _ if !value.starts_with('-') && mesh.is_none() => mesh = Some(PathBuf::from(value)),
            _ => return Err(unknown_argument("asset lighten", &value, asset_usage)),
        }
    }
    Ok(LightenOptions {
        mesh: mesh.ok_or("RUSTY_ARGUMENT: rusty asset lighten needs a mesh file")?,
        output: output.ok_or("RUSTY_ARGUMENT: rusty asset lighten needs --output <file>")?,
        leaf_slots,
        leaves,
        branches,
        cover,
    })
}

fn parse_cube_objects(values: Vec<String>) -> Result<CubeObjectsOptions, String> {
    let mut values = values.into_iter();
    let mut options = CubeObjectsOptions::default();
    while let Some(value) = values.next() {
        match value.as_str() {
            "--output" => {
                options.out = Some(PathBuf::from(required_value(&mut values, "--output")?))
            }
            _ if !value.starts_with('-') => options.files.push(PathBuf::from(value)),
            _ => return Err(unknown_argument("asset cube-objects", &value, asset_usage)),
        }
    }
    if options.files.is_empty() {
        return Err("RUSTY_ARGUMENT: rusty asset cube-objects needs a model's file".to_owned());
    }
    Ok(options)
}

fn parse_pack_content(values: Vec<String>) -> Result<PackContentOptions, String> {
    let mut values = values.into_iter();
    let mut directory = None;
    let mut output = None;
    let mut compress = false;
    while let Some(value) = values.next() {
        match value.as_str() {
            "--output" => output = Some(PathBuf::from(required_value(&mut values, "--output")?)),
            "--compress" => compress = true,
            _ if !value.starts_with('-') && directory.is_none() => {
                directory = Some(PathBuf::from(value))
            }
            _ => return Err(unknown_argument("pack-content", &value, pack_content_usage)),
        }
    }
    Ok(PackContentOptions {
        directory: directory
            .ok_or("RUSTY_ARGUMENT: rusty pack-content needs a content directory")?,
        output: output.ok_or("RUSTY_ARGUMENT: rusty pack-content needs --output <file>")?,
        compress,
    })
}

pub fn parse_unpack_content(values: Vec<String>) -> Result<CommandName, String> {
    let mut values = values.into_iter();
    let mut container = None;
    let mut output = None;
    while let Some(value) = values.next() {
        match value.as_str() {
            "--output" => output = Some(PathBuf::from(required_value(&mut values, "--output")?)),
            _ if !value.starts_with('-') && container.is_none() => {
                container = Some(PathBuf::from(value))
            }
            _ => {
                return Err(unknown_argument(
                    "unpack-content",
                    &value,
                    unpack_content_usage,
                ))
            }
        }
    }
    Ok(CommandName::UnpackContent {
        container: container
            .ok_or("RUSTY_ARGUMENT: rusty unpack-content needs a container file")?,
        output: output.ok_or("RUSTY_ARGUMENT: rusty unpack-content needs --output <directory>")?,
    })
}

fn parse_install(values: Vec<String>) -> Result<InstallOptions, String> {
    let mut values = values.into_iter();
    let mut options = InstallOptions {
        project: None,
        archive: None,
        verified_sha256: None,
    };
    while let Some(value) = values.next() {
        match value.as_str() {
            "--project" => {
                options.project = Some(PathBuf::from(required_value(&mut values, "--project")?))
            }
            "--archive" => {
                options.archive = Some(PathBuf::from(required_value(&mut values, "--archive")?))
            }
            "--verified-sha256" => {
                options.verified_sha256 = Some(required_value(&mut values, "--verified-sha256")?)
            }
            _ => return Err(unknown_argument("install", &value, install_usage)),
        }
    }
    if options.verified_sha256.is_some() && options.archive.is_none() {
        return Err("RUSTY_ARGUMENT: --verified-sha256 describes an --archive".to_owned());
    }
    Ok(options)
}

fn parse_update(values: Vec<String>) -> Result<UpdateOptions, String> {
    let mut values = values.into_iter();
    let mut options = UpdateOptions {
        project: None,
        to: None,
        check: false,
    };
    while let Some(value) = values.next() {
        match value.as_str() {
            "--project" => {
                options.project = Some(PathBuf::from(required_value(&mut values, "--project")?))
            }
            "--to" => {
                let version = required_value(&mut values, "--to")?;
                pair::validate_version(&version)?;
                options.to = Some(version);
            }
            "--check" => options.check = true,
            _ => return Err(unknown_argument("update", &value, update_usage)),
        }
    }
    Ok(options)
}

fn parse_status(
    values: Vec<String>,
    command: &str,
    usage: fn() -> String,
) -> Result<StatusOptions, String> {
    let mut values = values.into_iter();
    let mut options = StatusOptions { project: None };
    while let Some(value) = values.next() {
        match value.as_str() {
            "--project" => {
                options.project = Some(PathBuf::from(required_value(&mut values, "--project")?))
            }
            _ => return Err(unknown_argument(command, &value, usage)),
        }
    }
    Ok(options)
}

fn required_value(values: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    values
        .next()
        .ok_or_else(|| format!("RUSTY_ARGUMENT: {flag} requires a value"))
}

fn unknown_argument(command: &str, value: &str, usage: fn() -> String) -> String {
    format!(
        "RUSTY_ARGUMENT: rusty {command} does not accept `{value}`\n\n{}",
        usage()
    )
}

fn usage() -> String {
    format!(
        "rusty: build, run and update a Rusty Engine product

usage: rusty <command> [options]

commands:
  status        show the pinned Engine pair, whether it is installed, paths, dev sessions and
                missing prerequisites
  install       install the pinned SDK/runtime pair into the shared cache (once; later use works
                offline); --archive <pair.tar.gz> installs one you already have
  update        move the pin to a newer published pair, install it, and list what changed
  demo          start one of the Engine repository's rendering demos in a window on the newest
                published pair, from an Engine checkout; without a name, list them
  build         restore, build and stage the product; --aot also publishes NativeAOT;
                --pack <release-dir> [--compress] writes a release product.rpak;
                --release <release-dir> writes a release a player runs as it is
  dev           build and run the product on its pinned runtime, rebuilding on source changes
  dev start     the same in the background, one per project; prints where it serves
  dev status    whether the project's background session runs
  dev stop      stop a session: the project's (--project) or any one by `<id|port>`
  dev list      every dev session on this machine, with its id, URL, idle time and label;
                --all adds those that ended for a reason (such as idle expiry) in the last day
  dev keep      keep a session from stopping when idle (`<id|port>`, `--off` to undo)
  dev prune     clear the records of sessions that ended without cleaning up
  pack-content  pack one content directory into a container a product opens at run time
  inspect-content
                print a container's content identity and entries as JSON
  unpack-content
                write a container's files, uncompressed, into a new directory
  asset check   check a GLB before a product ships it, as JSON, without changing it
  asset lighten write a lighter mesh of a tree, for farther off or for its shadow
                (exit 0 admitted, 1 refused, 2 unreadable)
  check-product check the renderer settings in a staged product.json, as staging does

Run `rusty <command> --help` for a command's options.

Everyday use, from the product repository. Its Directory.Build.props names the default project
with <{project}>src/Game/Game.csproj</{project}>, so --project can be left out:
  rusty status
  rusty install
  rusty dev                           foreground; Ctrl+C stops it
  rusty dev start --label <who>       background; prints its id and URL
  rusty dev list
  rusty dev stop <id|port>
  rusty update --check
  rusty update
  rusty build --aot

Dev sessions: every `rusty dev` is listed by `rusty dev list`, one per project unless
`--instance <name>` runs another. Stop one with `rusty dev stop`, never by killing rusty or
rusty-product-host processes: on a shared machine they belong to other sessions. A session unused
for {idle} minutes (no input, control, live-debug command, page attaching or restage; a page that
only watches does not count) stops itself. `--keep` or `rusty dev keep <id>` keeps one;
`--idle-timeout <minutes>` or devIdleMinutes in {config} sets the limit (0 never). Leave out
--port: a free port is chosen and printed. A fixed port inside the machine's ephemeral range
(often 32768-60999) is refused, because outgoing connections borrow those ports.

Development state is disposable. Everything under a product's .runtime/ (dev logs, session
records, saves and other persistence from test runs) may be deleted, reset or made unreadable by
a pair update, a restage or a clean, and is never migrated between versions. Don't spend effort
preserving or migrating it. If one save or file must be kept, for a reproduction or a test,
copy it out of .runtime/ to a place the product owns (a committed fixture such as
tests/fixtures/, or your evidence location), note what it shows and which pair made it, and load
it from there.

The pin is the one <{pin}> element in the product's {pin_file}.
Nothing moves it except `rusty update`. Installed pairs and the dev session list live in {cache}
(under XDG_CACHE_HOME when set). Its {config} may set {{\"releases\": \"<url>\"}} (a release mirror),
{{\"localOutput\": \"<dir>\"}} (keep build output and .runtime state there instead of in each checkout;
`rusty status` shows where) and {{\"devIdleMinutes\": <minutes>}}.

Get or refresh this command:
  {bootstrap}",
        project = pair::PROJECT_ELEMENT,
        idle = DEFAULT_IDLE_MINUTES,
        pin = pair::PIN_ELEMENT,
        pin_file = pair::PIN_FILE,
        cache = pair::cache_root().map_or_else(|error| error, |root| root.display().to_string()),
        config = pair::CONFIG_FILE,
        bootstrap = BOOTSTRAP,
    )
}

pub fn dev_usage() -> String {
    format!("usage: rusty dev [--project <ordinary-product.csproj>] [--port <u16>] [--bind-host <IPv4>] [--live-debug]
                 [--headless [--chromium <executable>]] [--output <stream|window>]
                 [--audio-output <stream|device-optional|device-required>] [--window-ui <servo|chromium>]
                 [--cef-switch <name[=value]>]... [--servo-pref <name=value>]...
                 [--record <folder> | --replay <folder> [--replay-rate <max|number>]]
                 [--diagnostics-log <file>] [--label <text>] [--keep] [--idle-timeout <minutes>]
                 [--instance <name>] [--allow-ephemeral-port]
                 [--runtime <runtime-pack> | --engine-source <rusty-engine-source>]
       rusty dev start [the same options]
       rusty dev stop|status [--project <ordinary-product.csproj>] [--instance <name>]
       rusty dev stop <id|port>
       rusty dev list [--json] [--all]
       rusty dev keep <id|port> [--off]
       rusty dev prune

Without --project, the product is the one the nearest Directory.Build.props at or above the current
directory names, relative to itself, with <RustyEngineProject>src/Game/Game.csproj</RustyEngineProject>.

Builds and stages the product through its SDK, starts it on CoreCLR, and restages when declared
C#, UI or content inputs change. UI, content-bundle and RustyEngineLiveContent edits reload into the
running product; other edits replace the runtime. A content file whose bytes its staged copy already
holds (a content source save) needs neither.

One session runs per project, foreground or background: a second is refused while one runs.
`--instance <name>` runs another beside it under its own name (crew playtest runs one host per
playtest session this way); stop and status take the same --instance.

`rusty dev start` runs the same session in the background: it returns once the
product serves and prints {{id, url, port, pid, runtimeInstanceId, persistenceRoot, log}} as JSON, or exits
nonzero with the log's tail if staging or startup failed. `rusty dev stop` ends that project's session
and disposes the product as Ctrl+C would; `rusty dev status` reports it. The session's log lives in
the repository's .runtime/dev/, one directory per project path, or under this machine's
localOutput when its config.json names one (`rusty status` shows where).

Every `rusty dev`, foreground or background, is in this machine's session list (`rusty dev list`;
`--json` for the records). `rusty dev stop <id|port>` stops any of them gracefully, then signals
only the processes its record names: `rusty dev`, its host supervisor, and the process groups of
its runtime and headless browser. Never stop a host by killing processes by name: on a shared
machine they belong to other sessions. `--label` says who or what a session is for. A session that
ends for a reason a caller must see (idle-expired, port-unavailable, project-removed) keeps its
record for a day, listed by `rusty dev list --all`; a session that stopped or crashed leaves none.
In window output, closing the window or the product's own Quit (`Host.RequestExit`) stops the
session the same way, rather than restarting it.

A session unused for {idle} minutes stops itself. Use is input, a control or lifecycle call, a live-debug
command, a page attaching or a restage; a page or browser that only watches is not use. `--keep` or
`rusty dev keep <id|port>` keeps a session (an owner's long-running host) until `--off`;
`--idle-timeout <minutes>` or {{\"devIdleMinutes\": <minutes>}} in config.json sets the limit, 0 for
never. Window output never expires: the window is someone's.

Leave out --port and a free port is chosen and printed. A fixed port inside this machine's
ephemeral range (often 32768-60999) is refused before anything starts: outgoing connections borrow
those ports, so one can be taken with nothing listening. Choose one below the range, or pass
--allow-ephemeral-port to keep a port deliberately. A port that is taken stops the host at once
with PRODUCT_HOST_BIND.

Everything under .runtime/ is disposable test state (logs, records, saves) that a pair update,
restage or clean may delete or invalidate, and nothing migrates it. Copy a save that must be kept
to a place the product owns and load it from there.

The runtime is the pair pinned in the product's Directory.Build.props, installed by `rusty install`.
In a pinned product that pair's own `rusty` runs `rusty dev`, `rusty dev start` and `rusty build`
with the arguments as given, so its supervisor matches its host; `--help` there shows that copy's
help, whose options are the ones that apply.
A product whose project sets RustyEngineProductRenderOutput=window (or a run with --output window)
opens in a native window; the first such run downloads the pair's desktop runtime pack (Chromium's
runtime for the UI) into the cache beside the pair.

  --port, --bind-host  where the browser host listens
  --live-debug         enable the live-debug command surface
  --headless           run unattended: a headless Chromium page keeps the world drawing and the UI mounted
  --chromium           the Chromium executable --headless opens (else one on PATH)
  --output             stream (the default) or window, for this launch
  --audio-output       stream plays in the watching pages (the default with stream output); device-required
                       fails the load without an audio device; device-optional runs silent
  --window-ui          servo (the default) or chromium draws the window's UI page, for this launch
  --cef-switch         a Chromium switch for the window's UI page, e.g. remote-debugging-port=9333
  --servo-pref         a Servo preference for the window's UI page, name=value
  --record             record the session in this folder: what the player did, what the workers
                       answered and when, and the saves it started from
  --replay             play a recorded session again and say where it first differs
  --replay-rate        times the recorded speed (1), or max
  --diagnostics-log    write the host's NDJSON diagnostics to this file
  --label              who or what the session is for, shown by `rusty dev list`
  --keep               never stop this session for being idle
  --idle-timeout       minutes unused before the session stops itself (0 never)
  --instance           run another session of a project that already has one, under this name
  --allow-ephemeral-port  accept a fixed --port inside the machine's ephemeral range
  --runtime            Engine contributors: use this runtime pack instead of the pin
  --engine-source      Engine contributors: build the SDK and runtime from this checkout

This command never invokes Cargo and never searches for an adjacent Engine checkout.

Examples:
  rusty dev --output window
  rusty dev --project src/Game/Game.csproj --live-debug --headless
  rusty dev start --project src/Game/Game.csproj --live-debug --label agent:reviewer
  rusty dev list
  rusty dev stop 30302
  rusty dev start --keep --bind-host 0.0.0.0 --port 30400", idle = DEFAULT_IDLE_MINUTES)
}

fn demo_usage() -> String {
    "usage: rusty demo [<name> [--pair <version>] [--here] [any `rusty dev` option]]

Without a name, lists the rendering demos of the Engine checkout around the current directory
(its fixtures/demos.json).

With one, builds that demo from the checkout on the newest published Engine pair and opens it in
a window, with live debug on. The pair and its desktop pack are downloaded the first time; without
a network the newest pair installed here is used. Ctrl+C, or closing the window, stops it.

  --pair       run on this published pair instead
  --here       run the checkout's demo even when it changed after the pair was built; without it
               the demo then runs as it stood at the pair's commit
  other options go to `rusty dev`, as --output stream --headless

Examples:
  rusty demo
  rusty demo voyage
  rusty demo forest --pair 0.1.0-dev.ba3ce495aff6"
        .to_owned()
}

fn build_usage() -> String {
    "usage: rusty build [--project <product.csproj>] [--aot] [--pack <release-dir> [--compress]] [--engine-source <rusty-engine-source>]
       rusty build [--project <product.csproj>] [--aot] --release <release-dir> [--compress]
                   [--runtime <runtime-pack> | --engine-source <rusty-engine-source>]
       rusty build [--project <product.csproj>] --web <page-dir> [--live-debug]

Restores against the pinned SDK in the shared cache, builds, and stages the CoreCLR product bundle
(the SDK target StageRustyEngineCoreClrProduct). --aot runs VerifyRustyEngineAot, which also
publishes the NativeAOT product. Compiler output and dotnet's exit code are passed through.
Without --project, it builds the repository's <RustyEngineProject> default, as `rusty dev` does.
In a pinned product the pair's own `rusty` does all of this with the arguments as given, unless
--runtime or --engine-source chooses something else; `rusty build --help` there shows its help.
--pack, --release and --web build the product's C# in Release; staging alone uses the project's own
Configuration, Debug by default, as `rusty dev` does. --pack and --release also precompile it for
this machine's platform, except with --aot; that needs a NuGet package of .NET's the first time.

--pack then writes the staged Product as a release: <release-dir>/product.rpak holds product.json,
the UI and the content; the CoreCLR assemblies or NativeAOT module are copied loose beside it.
Run it with `rusty-product-host --product <release-dir>/product.rpak --loader <coreclr|nativeaot>`.
--compress stores each file zstd shrinks by at least a tenth compressed (text and JSON, not media);
the rest stay raw.

--release writes a complete release instead, for this machine's platform, that runs where no rusty,
.NET SDK, .NET runtime or checkout is installed:
  <launcher>            RustyEngineProductLauncherName (default: the assembly name), .exe on Windows;
                        what a player starts. It runs bin/rusty-product-host on product.rpak with the
                        product's loader and the player's data directory for the product id
                        (XDG_DATA_HOME or ~/.local/share, %LOCALAPPDATA% on Windows,
                        ~/Library/Application Support on macOS) as its persistence root,
                        passing on its own arguments. On Windows it opens no
                        console; the host's output goes to last-run.log there.
  product.rpak, coreclr/ or native/   as --pack writes them
  bin/                  the host and the libraries it loads beside itself (nethost, ANGLE, DLSS)
  lib/cef/              Chromium's runtime, only when RustyEngineProductWindowUi is chromium
  share/browser/        the host's browser shell
  share/third-party/    the licences, with the .NET runtime's in dotnet/
  dotnet/               the .NET runtime the product and its tools target, for CoreCLR and the tools
  tools/<project>/      each RustyEngineProductTool project, published to run on dotnet/
The host comes from the pinned pair's runtime pack, its desktop pack for window output, or
--runtime. Rebuilding replaces those entries and keeps anything else, such as content containers a
player installed beside product.rpak.

--web writes the product's browser page instead: a folder of static files any web server serves,
for a Chromium-family browser with WebGPU. The product's sources are compiled again for the browser
(Mono AOT) with the pinned pair's web pack, which `rusty` fetches on the first --web; the machine
needs the .NET workload `wasm-tools` (`dotnet workload install wasm-tools`). The folder holds the
page, the product's module in _framework/, its UI in product-ui/, its staged Product in
product.rpak and product-bootstrap.json, which names the pair and the product's commit. Rebuilding
replaces those and keeps anything else. --live-debug makes it a playtest page, as `rusty dev
--live-debug` is: the page's script may run debug commands and install content containers from
its site (web/README.md in the Engine repository).

Plain `dotnet build`, `dotnet test` and `dotnet run` resolve the same SDK: the product's
Directory.Build.props declares the pinned pair's feed (`rusty status` checks it).

Examples:
  rusty build --project src/Game/Game.csproj
  rusty build --project src/Game/Game.csproj --aot
  rusty build --project src/Game/Game.csproj --pack release
  rusty build --project src/Game/Game.csproj --pack release --compress
  rusty build --release release --compress
  rusty build --web page --live-debug"
        .to_owned()
}

fn pack_content_usage() -> String {
    "usage: rusty pack-content <directory> --output <file> [--compress]

Packs every file under <directory>, at its directory-relative path, into one content container: the
format `rusty build --pack` writes, with each file's length and SHA-256, and no product manifest,
UI or code. Files that <directory>/.rusty-exclude names are left out, as SDK staging leaves them
out of a content bundle, and so is that file: one pattern per line, such as `source/**` or
`**/Thumbs.db`, `**` matching any number of directories and `*` any run of characters in a name. A running product opens it with `Content.OpenContainer(path)` as an ordinary content
bundle. --compress stores each file zstd shrinks by at least a tenth compressed. The file appears
at <file> by rename once complete; the output must lie outside <directory>.

Example:
  rusty pack-content modules/srd-ruleset --output library/srd-ruleset.rpak --compress"
        .to_owned()
}

fn inspect_content_usage() -> String {
    "usage: rusty inspect-content <file.rpak>

Prints one JSON object describing a content container, reading only its header and inventory:

  {\"path\": \"<file.rpak>\", \"identity\": \"<64 hex digits>\",
   \"entries\": [{\"path\", \"byteLength\", \"sha256\"}, ...]}

identity is the identity `Content.OpenContainer(path)` reports for it (ProductContentBundle.Identity
as hex), built from the SHA-256 the inventory records for each file. Entries are in path order;
byteLength and sha256 describe each file uncompressed. A container is read by the pair that wrote
it: run the pinned pair's `runtime-pack/bin/rusty` (under the cache `rusty status` shows).

Example:
  rusty inspect-content library/srd-ruleset.rpak"
        .to_owned()
}

fn unpack_content_usage() -> String {
    "usage: rusty unpack-content <file.rpak> --output <directory>

Writes every file of a content container, uncompressed, at its relative path in a new directory:
the directory `rusty pack-content` packs back into a container of the same identity. The directory
appears at <directory> by rename once complete; an existing <directory> is refused, as is an entry
whose path is not relative and normalized. Run the pinned pair's `rusty`, as for inspect-content.

Example:
  rusty unpack-content library/srd-ruleset.rpak --output build/modules/srd-ruleset"
        .to_owned()
}

fn check_product_usage() -> String {
    "usage: rusty check-product <product.json>

Reads the renderer settings a project's properties staged, as this pair's runtime will, and names
the property of one it cannot read (exit 1). Staging runs the pinned pair's `rusty` for this, so a
misspelt value fails the build.

Example:
  rusty check-product .runtime/coreclr/product.json"
        .to_owned()
}

fn asset_usage() -> String {
    "usage: rusty asset check <file.glb>
       rusty asset lighten <mesh> --output <file.rstatmsh> [--leaf-slot <number>]...
                           [--leaves <share>] [--branches <share>] [--cover <share>]
       rusty asset cube-objects <file.json>... [--output <folder>]

`check` checks a standalone GLB: it decodes and measures it as Animation.OpenAnimatedMeshFromContent does,
and adds the checks a running product, which trusts its content, does not make (supported
extensions, embedded-only resources, image types, topology and finite values). It prints one JSON
object:

  {\"path\": \"<file.glb>\", \"admitted\": true|false,
   \"diagnostics\": [{\"severity\", \"code\", \"locus\", \"message\", \"remedy\"}, ...]}

Codes are the asset importer's (externalResource, unsupportedFeature, invalidContainer, ...); the
locus names the GLB JSON member. The file is read and never written. It exits 0 when admitted, 1
when refused, and 2 when the file cannot be read. The rules are those of the `rusty` that runs:
run the pinned pair's `runtime-pack/bin/rusty` (under the cache `rusty status` shows) to check
against the pair a product pins.

`lighten` writes the mesh Graphics.CreateFoliageMesh would make, so that a game loads it and never
makes it. The mesh is a static mesh: a binary one (.rstatmsh) or its JSON form. Its groups on each
--leaf-slot keep the share --leaves of their cards (1), the others about --branches of their
triangles (0.2). With --cover above 0 the cards shrink to that share and all of it is one opaque
group, to cast the plant's shadow. A lighter mesh is made several times as fast from a lighter one
than from the plant. It prints the triangles it read and wrote as one JSON object. Load the file with
Graphics.CreateStaticMeshFromContentReference.

`cube-objects` checks every `voxel_model` in files of the Voxel Lab and writes each as
<folder>/<id>.cubeobject, which VoxelBodies.OpenModel opens. It prints one JSON object:

  {\"models\": [{\"id\", \"path\", \"packed\", \"bodies\", \"cells\", \"errors\", \"warnings\"}, ...]}

A warning is about what a game can show but hardly means, such as a table that would tip over. With
an error in any model it writes none and exits 1. Without --output it only checks.

Examples:
  rusty asset check exports/knight.glb
  rusty asset lighten trees/oak.rstatmsh --leaf-slot 1 --output content/oak-middle.rstatmsh
  rusty asset lighten trees/oak.rstatmsh --leaf-slot 1 --leaves 0.25 --cover 0.4 --output content/oak-shadow.rstatmsh
  rusty asset cube-objects models/furniture.json --output content/objects"
        .to_owned()
}

fn install_usage() -> String {
    format!(
        "usage: rusty install [--project <path>] [--archive <pair.tar.gz> [--verified-sha256 <digest>]]

Installs the Engine SDK/runtime pair pinned by the product (the <{pin}> element in the nearest
{pin_file} at or above --project, default the current directory). It downloads the pair once,
checks its SHA-256 and identity, and keeps it in the shared cache for every product. Installing
never changes the pin. An already installed pair needs no network.

--archive installs a pair archive you already have; its .sha256 file must sit beside it.
--verified-sha256 <digest> is the archive's SHA-256 as the caller has just computed it, as the
bootstrap scripts do; it is compared with the .sha256 file instead of hashing the archive again.

Examples:
  rusty install
  rusty install --project ~/dev/my-game
  rusty install --archive ~/Downloads/rusty-engine-csharp-pair-0.1.0-dev.abc123def456-linux-x64.tar.gz",
        pin = pair::PIN_ELEMENT,
        pin_file = pair::PIN_FILE,
    )
}

fn update_usage() -> String {
    "usage: rusty update [--project <path>] [--to <version>] [--check]

Moves the product's pin to the newest published Engine pair (or --to an exact version): installs
it, rewrites the pin, and lists the release notes for every pair between the old pin and the new
one. Commit the changed Directory.Build.props with any product changes the notes call for.

  --check  report the newest pair and its notes without installing or changing anything
  --to     choose an exact published version, for example 0.1.0-dev.abc123def456

Examples:
  rusty update --check
  rusty update
  rusty update --to 0.1.0-dev.abc123def456"
        .to_owned()
}

fn status_usage() -> String {
    "usage: rusty status [--project <path>]

Shows the product's pinned pair and where its pin lives, whether that pair is installed, the
runtime pack and SDK feed paths, the pairs in the shared cache, and missing or mismatched
prerequisites. Exits 1 when the product cannot run yet. Works offline.

The project-shape check covers the whole repository, or with --project <product.csproj> only that
project, the projects it references and the .props/.targets files above them. A reference that
follows the pin must be exact; a project that pins Rusty.Engine its own way is listed as a note and
does not affect readiness.

Examples:
  rusty status
  rusty status --project src/Game/Game.csproj"
        .to_owned()
}

/// The options `rusty dev --project Product.csproj <extra>` parses to.
#[cfg(test)]
pub fn dev_options(extra: &[&str]) -> DevOptions {
    let arguments = Arguments::parse(
        ["dev", "--project", "Product.csproj"]
            .iter()
            .chain(extra)
            .map(|value| (*value).to_owned()),
    )
    .expect("dev options");
    let CommandName::Dev(options) = arguments.command else {
        panic!("dev command");
    };
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_level_help_names_every_command() {
        // The commands are read from `Arguments::parse`'s own dispatch arms,
        // so a new command or dev subcommand cannot skip this check.
        let source = include_str!("arguments.rs");
        let start = source
            .find("    pub fn parse(values: impl IntoIterator<Item = String>)")
            .unwrap();
        let end = start + source[start..].find("    const fn help(").unwrap();
        let mut commands = Vec::new();
        for line in source[start..end].lines().map(str::trim_start) {
            let (prefix, arm) = if let Some(arm) = line.strip_prefix("Some(\"") {
                ("dev ", arm)
            } else if let Some(arm) = line.strip_prefix('"') {
                ("", arm)
            } else {
                continue;
            };
            if let Some((name, rest)) = arm.split_once('"') {
                let rest = rest.trim_start_matches(')').trim_start();
                if (rest.starts_with("=>") || rest.starts_with("if ")) && name != "help" {
                    commands.push(format!("{prefix}{name}"));
                }
            }
        }
        for expected in [
            "dev",
            "dev start",
            "dev list",
            "dev prune",
            "asset",
            "build",
        ] {
            assert!(
                commands.iter().any(|command| command == expected),
                "{commands:?}"
            );
        }
        // Each entry of the help's command list, by its exact name column:
        // `dev start` does not stand in for a missing `dev` line.
        let listed = |help: &str| -> Vec<String> {
            help.lines()
                .skip_while(|line| *line != "commands:")
                .skip(1)
                .take_while(|line| !line.is_empty())
                .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
                .map(|line| line.trim().split("  ").next().unwrap().to_owned())
                .collect()
        };
        // A command whose subcommands are not dispatched here (`asset`) is
        // named with them (`asset check`); one with dispatched subcommands
        // (`dev`) needs its own line besides theirs.
        let named = |entries: &[String], command: &str| {
            let subcommands = format!("{command} ");
            entries.iter().any(|entry| entry == command)
                || (!commands.iter().any(|other| other.starts_with(&subcommands))
                    && entries.iter().any(|entry| entry.starts_with(&subcommands)))
        };
        let help = usage();
        let entries = listed(&help);
        for command in &commands {
            assert!(
                named(&entries, command),
                "`rusty {command}` is dispatched but missing from `rusty --help`: {entries:?}"
            );
        }
        let without_dev: String = help
            .lines()
            .filter(|line| !line.starts_with("  dev           "))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !named(&listed(&without_dev), "dev"),
            "a missing standalone `dev` line is noticed"
        );
    }

    #[test]
    fn a_demo_takes_its_name_a_pair_and_dev_options() {
        let parse = |values: &[&str]| parse_demo(values.iter().map(|&v| v.to_owned()).collect());
        assert_eq!(parse(&[]).unwrap(), DemoOptions::default());
        let options = parse(&["voyage", "--output", "stream", "--pair", "0.1.0-dev.a"]).unwrap();
        assert_eq!(options.name.as_deref(), Some("voyage"));
        assert_eq!(options.pair.as_deref(), Some("0.1.0-dev.a"));
        assert_eq!(options.dev, ["--output", "stream"]);
        assert!(!options.here && parse(&["voyage", "--here"]).unwrap().here);
        assert!(parse(&["--pair", "0.1.0-dev.a"]).is_err());
    }

    #[test]
    fn dev_options_are_explicit_and_coreclr_scoped() {
        let arguments = Arguments::parse([
            "dev".to_owned(),
            "--project".to_owned(),
            "Product.csproj".to_owned(),
            "--runtime".to_owned(),
            "/runtime-pack".to_owned(),
            "--bind-host".to_owned(),
            "127.0.0.1".to_owned(),
            "--port".to_owned(),
            "9348".to_owned(),
            "--live-debug".to_owned(),
        ])
        .expect("dev options parse");
        let CommandName::Dev(options) = arguments.command else {
            panic!("dev command");
        };
        assert_eq!(options.project, PathBuf::from("Product.csproj"));
        assert_eq!(options.runtime, Some(PathBuf::from("/runtime-pack")));
        assert_eq!(options.bind_host.as_deref(), Some("127.0.0.1"));
        assert_eq!(options.port, Some(9348));
        assert!(options.live_debug);
        assert!(!options.headless);
    }

    #[test]
    fn runtime_and_source_overrides_cannot_be_combined() {
        let error = Arguments::parse([
            "dev".to_owned(),
            "--project".to_owned(),
            "Product.csproj".to_owned(),
            "--runtime".to_owned(),
            "/runtime-pack".to_owned(),
            "--engine-source".to_owned(),
            "/engine".to_owned(),
        ])
        .expect_err("ambiguous runtime source is rejected");
        assert!(error.contains("mutually exclusive"));
    }
}
