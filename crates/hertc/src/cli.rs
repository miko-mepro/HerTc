use hertc::endpoint::{EndpointCatalog, ProfileId};

pub(crate) const USAGE: &str = "用法：hertc [--session <名称>] [--remote <ssh 目标>]
      hertc --version
      hertc update [--check | --force]
      hertc machine add <ssh 目标> [--label <标签>] [--remote-session <名称>]
      hertc machine list
      hertc machine select <ProfileId|local>";

pub(crate) enum Command {
    Connect {
        session: Option<String>,
        remote: Option<String>,
    },
    Machine(Machine),
    Update(hertc::update::Mode),
    Version,
}

pub(crate) enum Machine {
    Add {
        target: String,
        label: Option<String>,
        session: Option<String>,
    },
    List,
    Select(Option<ProfileId>),
}

impl Machine {
    pub(crate) fn run(self) -> Result<(), String> {
        match self {
            Self::Add {
                target,
                label,
                session,
            } => {
                let id = EndpointCatalog::add(target, label, session)?;
                println!("已登记 SSH endpoint {id}");
            }
            Self::List => {
                let catalog = EndpointCatalog::load()?;
                let selected = catalog.selected().map(|profile| &profile.id);
                println!("{} local\tLocal", selection_mark(selected.is_none()));
                for profile in catalog.profiles() {
                    let mark = selection_mark(selected == Some(&profile.id));
                    let status = if profile.enabled { "" } else { "\t已停用" };
                    println!("{mark} {}\t{}{status}", profile.id, profile.label);
                }
            }
            Self::Select(id) => EndpointCatalog::select(id)?,
        }
        Ok(())
    }
}

fn selection_mark(selected: bool) -> char {
    if selected { '*' } else { ' ' }
}

pub(crate) fn parse() -> Result<Command, String> {
    let mut args = std::env::args().skip(1).peekable();
    if args.next_if(|arg| arg == "machine").is_some() {
        return parse_machine(args.collect()).map(Command::Machine);
    }
    if args.next_if(|arg| arg == "update").is_some() {
        use hertc::update::Mode;
        return match (args.next().as_deref(), args.next()) {
            (None, None) => Ok(Command::Update(Mode::Install)),
            (Some("--check"), None) => Ok(Command::Update(Mode::Check)),
            (Some("--force"), None) => Ok(Command::Update(Mode::Force)),
            _ => Err("用法：hertc update [--check | --force]".into()),
        };
    }
    let mut session = None;
    let mut remote = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--session" => session = Some(args.next().ok_or("--session 需要一个会话名")?),
            "--remote" => remote = Some(args.next().ok_or("--remote 需要一个 ssh 目标")?),
            "-V" | "--version" => return Ok(Command::Version),
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("未知参数 {other}")),
        }
    }
    if remote.is_some() && session.is_none() {
        return Err("--remote 需要同时给出 --session".into());
    }
    Ok(Command::Connect { session, remote })
}

fn parse_machine(args: Vec<String>) -> Result<Machine, String> {
    match args.as_slice() {
        [command, target, options @ ..] if command == "add" => {
            let mut label = None;
            let mut session = None;
            let mut options = options.chunks_exact(2);
            if !options.remainder().is_empty() {
                return Err("machine add 的选项缺少值".into());
            }
            for pair in &mut options {
                match pair[0].as_str() {
                    "--label" if label.is_none() => label = Some(pair[1].clone()),
                    "--remote-session" if session.is_none() => session = Some(pair[1].clone()),
                    _ => return Err("machine add 的选项未知或重复".into()),
                }
            }
            Ok(Machine::Add {
                target: target.clone(),
                label,
                session,
            })
        }
        [command] if command == "list" => Ok(Machine::List),
        [command, target] if command == "select" => {
            let profile = if target == "local" {
                None
            } else {
                Some(ProfileId::parse(target.clone())?)
            };
            Ok(Machine::Select(profile))
        }
        _ => Err("machine 需要 add、list 或 select 及对应参数".into()),
    }
}
