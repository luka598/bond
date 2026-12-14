use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

//
// LLM (completion) primitives
//

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageContent {
    None,
    Reasoning { content: String },
    Text { content: String },
    Error { content: String },
    FunctionCall { name: String, arguments: Vec<String> },
    FunctionResult { name: String, content: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    #[serde(rename = "llm")]
    LLM,
    System,
    Function,
    Bond,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Message {
    pub content: MessageContent,
    pub role: MessageRole,
    pub extra: HashMap<String, String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FunctionSignature {
    pub name: String,
}

pub struct Function {
    pub signature: FunctionSignature,
    pub callable: Box<dyn Fn(Vec<String>) -> String>,
}

pub type LLMRun = for<'a> fn(&'a [Message], &'a [FunctionSignature], &'a HashMap<String, String>) -> Pin<Box<dyn Future<Output = Vec<Message>> + Send + 'a>>;

//
// Session
//

pub struct Session {
    pub messages: Vec<Message>,
    pub functions: Vec<Function>,
    pub config: HashMap<String, String>,
    llm: LLMRun,
}

impl Session {
    pub fn new(config: HashMap<String, String>, llm: LLMRun) -> Self {
        Self {
            messages: Vec::new(),
            functions: Vec::new(),
            config: config,
            llm,
        }
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn set_config(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.config.insert(key.into(), value.into());
    }

    pub fn add_message(&mut self, message: Message) {
        self.messages.push(message);
    }

    pub fn add_function(&mut self, function: Function) {
        self.functions.push(function);
    }

    pub async fn one_cycle(&mut self) {
        loop {
            let signatures: Vec<FunctionSignature> = self.functions.iter().map(|f| f.signature.clone()).collect();

            let replies = (self.llm)(&self.messages, &signatures, &self.config).await;

            let mut again = false;

            for reply in replies {
                if reply.role == MessageRole::Function {
                    again = true;
                }

                let call = match &reply.content {
                    MessageContent::FunctionCall { name, arguments } => Some((name.clone(), arguments.clone(), reply.extra.clone())),
                    _ => None,
                };

                self.messages.push(reply);

                if let Some((name, arguments, extra)) = call {
                    let content = match self.functions.iter().find(|f| f.signature.name == name) {
                        Some(f) => MessageContent::FunctionResult {
                            name,
                            content: (f.callable)(arguments),
                        },
                        None => MessageContent::Error {
                            content: format!("Unknown function '{name}'."),
                        },
                    };

                    self.messages.push(Message {
                        content,
                        role: MessageRole::Function,
                        extra,
                    });
                }
            }

            if !again {
                break;
            }
        }
    }
}
