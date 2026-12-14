use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use bond_lib::core::{Function, FunctionSignature, Message, MessageContent, MessageRole, Session};
use clap::Parser;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct SessionData {
    messages: Vec<Message>,
    config: HashMap<String, String>,
    functions: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Output {
    Message(Message),
    Error { content: String },
}

#[derive(Parser)]
#[command(name = "print")]
struct Args {
    text: String,
    #[arg(long)]
    eol: Option<String>,
    #[arg(long, value_delimiter = ',')]
    functions: Vec<String>,
    #[arg(long)]
    session: Option<String>,
    #[arg(long)]
    config: Option<String>,
}

fn out(text: &str, eol: &str) {
    print!("{text}{eol}");
}

pub async fn main(args: &[String]) {
    let mut argv = vec!["print".to_string()];
    argv.extend_from_slice(args);
    let Args {
        text,
        eol,
        functions,
        session: session_path,
        config: config_path,
    } = Args::parse_from(argv);
    let eol = eol.as_deref().unwrap_or("\n");

    let config: HashMap<String, String> = match config_path.as_deref() {
        Some(path) => serde_json::from_str(&std::fs::read_to_string(path).expect("read config")).expect("parse config"),
        None => HashMap::new(),
    };
    let mut session = Session::new(config, bond_lib::llm_impl::openrouter::llm_run);

    if let Some(path) = session_path.as_deref().filter(|p| Path::new(p).exists()) {
        let loaded = session_load(path);
        session.messages = loaded.messages;
        session.functions = loaded.functions;
    }

    for name in functions {
        let path = PathBuf::from(&name);
        let path = path.canonicalize().unwrap_or(path);
        session.add_function(Function {
            signature: FunctionSignature { name },
            callable: Box::new(move |args: Vec<String>| call_function_file(&path, &args)),
        });
    }

    let last_n = session.messages.len();

    let user_msg = Message {
        content: MessageContent::Text { content: text.clone() },
        role: MessageRole::User,
        extra: HashMap::new(),
    };
    session.add_message(user_msg.clone());

    out(&serde_json::to_string(&Output::Message(user_msg)).expect("serialize output"), eol);

    session.one_cycle().await;
    for msg in &session.messages[last_n + 1..] {
        out(&serde_json::to_string(&Output::Message(msg.clone())).expect("serialize output"), eol);
    }

    if let Some(path) = session_path {
        session_save(&path, &session);
    }
}

fn session_save(path: &str, session: &Session) {
    let data = SessionData {
        messages: session.messages.clone(),
        config: session.config.clone(),
        functions: session.functions.iter().map(|f| f.signature.name.clone()).collect(),
    };
    std::fs::write(path, serde_json::to_string_pretty(&data).expect("serialize session")).expect("write session");
}

fn session_load(path: &str) -> Session {
    let data: SessionData = serde_json::from_str(&std::fs::read_to_string(path).expect("read session")).expect("parse session");
    let mut session = Session::new(data.config, bond_lib::llm_impl::openrouter::llm_run);
    for name in data.functions {
        let path = PathBuf::from(&name);
        let path = path.canonicalize().unwrap_or(path);
        session.add_function(Function {
            signature: FunctionSignature { name },
            callable: Box::new(move |args: Vec<String>| call_function_file(&path, &args)),
        });
    }
    for msg in data.messages {
        session.add_message(msg);
    }
    session
}

fn call_function_file(path: &Path, args: &[String]) -> String {
    match Command::new(path).args(args).output() {
        Ok(o) => {
            if o.status.success() {
                String::from_utf8_lossy(&o.stdout).into_owned()
            } else {
                format!("exit {}: {}", o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stderr))
            }
        }
        Err(_) => format!("unable to run the function {}", path.display()),
    }
}
