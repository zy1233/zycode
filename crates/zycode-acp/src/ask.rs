//! `ask_user_question`: the model asks the user one to four questions with options (design
//! `docs/specs/2026-12-22-structured-questions.md`). The question goes to the client as ACP
//! `session/elicitation` in form mode; the session offers the tool only when the client
//! announced `clientCapabilities.elicitation.form`, and a sub-agent never has it.
//!
//! `pi_agent_core/coding_tools/ask_user_question.py` is the same tool in `pi-python`: the texts
//! here and there are the same (`test_ask_user_question.py`).

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use zycode_core::tool::UpdateSink;
use zycode_core::{AgentTool, ToolAnnotations, ToolResult};

pub const NAME: &str = "ask_user_question";
pub const SNIPPET: &str = "Ask the user one to four questions with options to pick from";
pub const DESCRIPTION: &str = "Ask the user one to four questions, each with two to four options to pick from. The user can also type another answer. Use it only when the answer changes what you do next and you cannot find it yourself.";
pub const GUIDELINE: &str = "Use `ask_user_question` only when the user's choice changes what you do next (for example which of two designs, or which of several files) and you cannot find the answer yourself by reading files or running commands. Give each question two to four short options with a one-line description each; put the option you recommend first and add \"(recommended)\" to its label. Do not use it to ask for permission to run a tool: the user is asked for that already.";
/// The text of a result when the user closed the question with no answer.
pub const NO_ANSWER: &str =
    "The user did not answer. Go on with your best judgement, or ask in plain text.";
/// The text of a result when the client could not show the question.
pub const NOT_SHOWN: &str = "The question could not be shown to the user. Ask in plain text.";

pub const MAX_QUESTIONS: usize = 4;
pub const MIN_OPTIONS: usize = 2;
pub const MAX_OPTIONS: usize = 4;
pub const MAX_HEADER_CHARS: usize = 12;
pub const MAX_QUESTION_CHARS: usize = 300;
pub const MAX_LABEL_CHARS: usize = 60;
pub const MAX_DESCRIPTION_CHARS: usize = 200;

/// The `_meta` key of the request that holds the questions as the model wrote them (headers and
/// the descriptions of the options), for a zycode client; other clients read the schema.
pub const QUESTIONS_META: &str = "pi/questions";

/// One option of a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
}

/// One question, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub question: String,
    pub header: String,
    pub options: Vec<QuestionOption>,
    pub multi_select: bool,
}

impl Question {
    /// The key of the question in the form: `q1` to `q4`.
    pub fn key(index: usize) -> String {
        format!("q{}", index + 1)
    }
}

/// How the client answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The answers in question order; a question with no answer has an empty list.
    Accepted(Vec<Vec<String>>),
    /// The user closed the question (`decline` or `cancel`).
    NoAnswer,
}

/// Where the tool sends its form: the session's client.
#[async_trait]
pub trait AskHost: Send + Sync {
    /// The session's id.
    fn session_id(&self) -> String;
    /// Send the parameters of `session/elicitation` and give back the client's result.
    /// `Err(None)`: the client could not show it; `Err(Some(text))`: another failure.
    async fn elicit(&self, request: Value) -> Result<Value, Option<String>>;
}

pub struct AskTool {
    host: Arc<dyn AskHost>,
}

impl AskTool {
    pub fn new(host: Arc<dyn AskHost>) -> Self {
        Self { host }
    }
}

fn text_field<'a>(
    value: &'a Value,
    name: &str,
    where_: &str,
    min: usize,
    max: usize,
) -> Result<&'a str, String> {
    let text = value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{where_}: `{name}` must be a string"))?;
    let count = text.trim().chars().count();
    if count < min || text.chars().count() > max {
        return Err(format!(
            "{where_}: `{name}` must have {min} to {max} characters"
        ));
    }
    Ok(text)
}

/// The questions of a call, checked: 1 to 4 questions, 2 to 4 options each, labels that differ
/// within a question.
pub fn parse_questions(args: &Value) -> Result<Vec<Question>, String> {
    let items = args
        .get("questions")
        .and_then(Value::as_array)
        .ok_or("`questions` must be a list")?;
    if items.is_empty() || items.len() > MAX_QUESTIONS {
        return Err(format!("`questions` must have 1 to {MAX_QUESTIONS} items"));
    }
    let mut questions = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let where_ = format!("questions[{i}]");
        let question = text_field(item, "question", &where_, 1, MAX_QUESTION_CHARS)?;
        let header = text_field(item, "header", &where_, 1, MAX_HEADER_CHARS)?;
        let options = item
            .get("options")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("{where_}: `options` must be a list"))?;
        if options.len() < MIN_OPTIONS || options.len() > MAX_OPTIONS {
            return Err(format!(
                "{where_}: `options` must have {MIN_OPTIONS} to {MAX_OPTIONS} items"
            ));
        }
        let mut seen = HashSet::new();
        let mut parsed = Vec::new();
        for (j, option) in options.iter().enumerate() {
            let at = format!("{where_}.options[{j}]");
            let label = text_field(option, "label", &at, 1, MAX_LABEL_CHARS)?;
            let description = match option.get("description") {
                None | Some(Value::Null) => "",
                Some(_) => text_field(option, "description", &at, 0, MAX_DESCRIPTION_CHARS)?,
            };
            if !seen.insert(label.trim().to_lowercase()) {
                return Err(format!("{where_}: two options have the label {label:?}"));
            }
            parsed.push(QuestionOption {
                label: label.trim().to_string(),
                description: description.trim().to_string(),
            });
        }
        let multi_select = match item.get("multiSelect") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(format!("{where_}: `multiSelect` must be true or false")),
        };
        questions.push(Question {
            question: question.trim().to_string(),
            header: header.trim().to_string(),
            options: parsed,
            multi_select,
        });
    }
    Ok(questions)
}

/// The parameters of `session/elicitation` for the questions: a form with one property for
/// each question (`q1` to `q4`), a string with `oneOf` for one choice, an array with
/// `items.anyOf` for several. The questions as the model wrote them go in
/// `_meta["pi/questions"]`.
pub fn elicitation_request(session_id: &str, tool_call_id: &str, questions: &[Question]) -> Value {
    let mut properties = Map::new();
    for (i, q) in questions.iter().enumerate() {
        let choices: Vec<Value> = q
            .options
            .iter()
            .map(|o| json!({"const": o.label, "title": o.label}))
            .collect();
        let property = if q.multi_select {
            json!({"type": "array", "title": q.question, "description": q.header,
                "items": {"anyOf": choices}})
        } else {
            json!({"type": "string", "title": q.question, "description": q.header,
                "oneOf": choices})
        };
        properties.insert(Question::key(i), property);
    }
    let required: Vec<String> = (0..questions.len()).map(Question::key).collect();
    let message = if questions.len() == 1 {
        questions[0].question.clone()
    } else {
        format!("The agent asks {} questions.", questions.len())
    };
    json!({
        "sessionId": session_id,
        "toolCallId": tool_call_id,
        "mode": "form",
        "message": message,
        "requestedSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
        },
        "_meta": { (QUESTIONS_META): questions_json(questions) },
    })
}

/// The questions as the parameters name them.
pub fn questions_json(questions: &[Question]) -> Value {
    Value::Array(
        questions
            .iter()
            .map(|q| {
                json!({
                    "question": q.question,
                    "header": q.header,
                    "multiSelect": q.multi_select,
                    "options": q.options.iter().map(|o| json!({
                        "label": o.label, "description": o.description,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

/// The client's result of `session/elicitation`: `accept` with `content`, else no answer. A
/// value that is not one of the options is text that the user typed ("Other").
pub fn parse_answer(result: &Value, questions: &[Question]) -> Answer {
    if result.get("action").and_then(Value::as_str) != Some("accept") {
        return Answer::NoAnswer;
    }
    let content = result.get("content");
    let answers = (0..questions.len())
        .map(|i| {
            let value = content.and_then(|c| c.get(Question::key(i)));
            let mut picked: Vec<String> = match value {
                Some(Value::String(s)) => vec![s.clone()],
                Some(Value::Array(items)) => items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
                Some(Value::Number(n)) => vec![n.to_string()],
                Some(Value::Bool(b)) => vec![b.to_string()],
                _ => Vec::new(),
            };
            picked.retain(|s| !s.trim().is_empty());
            picked
        })
        .collect();
    Answer::Accepted(answers)
}

/// The result text for the model: one `"<question>" = "<answer>"` line for each question.
pub fn result_text(questions: &[Question], answers: &[Vec<String>]) -> String {
    let mut lines = vec!["The user answered:".to_string()];
    for (q, a) in questions.iter().zip(answers) {
        let answer = if a.is_empty() {
            "(no answer)".to_string()
        } else {
            a.join(", ")
        };
        lines.push(format!("\"{}\" = \"{}\"", q.question, answer));
    }
    lines.join("\n")
}

/// The `details` of an answered call: the questions, the answers by key, and a `facts` block
/// (X15) with one row for each question, so the answers show again in a session that is opened
/// again.
pub fn answered_details(questions: &[Question], answers: &[Vec<String>]) -> Value {
    let mut by_key = Map::new();
    let mut items = Vec::new();
    for (i, (q, a)) in questions.iter().zip(answers).enumerate() {
        by_key.insert(Question::key(i), json!(a));
        items.push(json!({
            "label": q.header,
            "value": if a.is_empty() { "(no answer)".to_string() } else { a.join(", ") },
        }));
    }
    json!({
        "questions": questions_json(questions),
        "answers": by_key,
        "blocks": [{"kind": "facts", "title": "Answers", "items": items}],
    })
}

fn option_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "label": {"type": "string", "minLength": 1, "maxLength": MAX_LABEL_CHARS,
                "description": "The text of the choice, one to five words."},
            "description": {"type": "string", "maxLength": MAX_DESCRIPTION_CHARS,
                "description": "What the choice means or what it costs, in one line."},
        },
        "required": ["label"],
    })
}

#[async_trait]
impl AgentTool for AskTool {
    fn name(&self) -> &str {
        NAME
    }
    fn label(&self) -> &str {
        "Ask the user"
    }
    fn description(&self) -> &str {
        DESCRIPTION
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MAX_QUESTIONS,
                    "description": "The questions, asked together.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "question": {"type": "string", "minLength": 1, "maxLength": MAX_QUESTION_CHARS,
                                "description": "The complete question, ending with a question mark."},
                            "header": {"type": "string", "minLength": 1, "maxLength": MAX_HEADER_CHARS,
                                "description": "A short label for the question, at most 12 characters (for example \"Database\")."},
                            "options": {"type": "array", "minItems": MIN_OPTIONS, "maxItems": MAX_OPTIONS,
                                "items": option_schema(),
                                "description": "Two to four choices. Do not add an \"Other\" choice: the user can always type another answer."},
                            "multiSelect": {"type": "boolean",
                                "description": "True when the user may pick more than one choice."},
                        },
                        "required": ["question", "header", "options"],
                    },
                },
            },
            "required": ["questions"],
        })
    }
    /// Asking changes nothing: no permission question, also in `ask` mode and Auto.
    fn annotations(&self) -> Option<ToolAnnotations> {
        Some(ToolAnnotations::READ_ONLY)
    }
    fn validate_arguments(&self, args: Value) -> Result<Value, String> {
        parse_questions(&args)?;
        Ok(args)
    }
    async fn execute(
        &self,
        tool_call_id: &str,
        args: Value,
        signal: CancellationToken,
        _on_update: UpdateSink,
    ) -> Result<ToolResult, String> {
        let questions = parse_questions(&args)?;
        let request = elicitation_request(&self.host.session_id(), tool_call_id, &questions);
        let result = tokio::select! {
            _ = signal.cancelled() => return Err("Cancelled".into()),
            result = self.host.elicit(request) => result,
        };
        let questions_value = questions_json(&questions);
        Ok(match result {
            Ok(result) => match parse_answer(&result, &questions) {
                Answer::Accepted(answers) => ToolResult::text(result_text(&questions, &answers))
                    .with_details(answered_details(&questions, &answers)),
                Answer::NoAnswer => ToolResult::text(NO_ANSWER)
                    .with_details(json!({"questions": questions_value, "answers": null})),
            },
            Err(None) => ToolResult::text(NOT_SHOWN).with_details(
                json!({"questions": questions_value, "answers": null, "error": "not shown"}),
            ),
            Err(Some(error)) => ToolResult::text(format!("{NOT_SHOWN} ({error})")).with_details(
                json!({"questions": questions_value, "answers": null, "error": error}),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn args() -> Value {
        json!({"questions": [
            {"question": "Which database?", "header": "Database", "options": [
                {"label": "SQLite (recommended)", "description": "One file, no server"},
                {"label": "Postgres", "description": "Needs a server"},
            ]},
            {"question": "Which parts?", "header": "Parts", "multiSelect": true, "options": [
                {"label": "API", "description": ""},
                {"label": "CLI", "description": ""},
                {"label": "UI", "description": ""},
            ]},
        ]})
    }

    struct Host {
        sent: Mutex<Option<Value>>,
        reply: Result<Value, Option<String>>,
    }

    #[async_trait]
    impl AskHost for Host {
        fn session_id(&self) -> String {
            "s1".into()
        }
        async fn elicit(&self, request: Value) -> Result<Value, Option<String>> {
            *self
                .sent
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(request);
            self.reply.clone()
        }
    }

    fn tool(reply: Result<Value, Option<String>>) -> (AskTool, Arc<Host>) {
        let host = Arc::new(Host {
            sent: Mutex::new(None),
            reply,
        });
        (AskTool::new(host.clone()), host)
    }

    fn sink() -> UpdateSink {
        Arc::new(|_| {})
    }

    fn text(result: &ToolResult) -> String {
        match &result.content[0] {
            zycode_core::ContentBlock::Text { text, .. } => text.clone(),
            other => panic!("not text: {other:?}"),
        }
    }

    #[test]
    fn the_arguments_are_checked() {
        assert!(parse_questions(&args()).is_ok());
        let bad = [
            json!({"questions": []}),
            json!({"questions": [{"question": "Q?", "header": "H", "options": [{"label": "A", "description": ""}]}]}),
            json!({"questions": [{"question": "Q?", "header": "a header that is too long", "options": [
                {"label": "A", "description": ""}, {"label": "B", "description": ""}]}]}),
            json!({"questions": [{"question": "Q?", "header": "H", "options": [
                {"label": "A", "description": ""}, {"label": "a", "description": ""}]}]}),
        ];
        for b in bad {
            assert!(parse_questions(&b).is_err(), "{b}");
        }
    }

    #[test]
    fn the_form_has_one_property_for_each_question() {
        let questions = parse_questions(&args()).unwrap();
        let request = elicitation_request("s1", "c1", &questions);
        assert_eq!(request["mode"], "form");
        assert_eq!(request["sessionId"], "s1");
        assert_eq!(request["message"], "The agent asks 2 questions.");
        let props = &request["requestedSchema"]["properties"];
        assert_eq!(props["q1"]["type"], "string");
        assert_eq!(
            props["q1"]["oneOf"][1],
            json!({"const": "Postgres", "title": "Postgres"})
        );
        assert_eq!(props["q2"]["type"], "array");
        assert_eq!(props["q2"]["items"]["anyOf"].as_array().unwrap().len(), 3);
        assert_eq!(request["requestedSchema"]["required"], json!(["q1", "q2"]));
        assert_eq!(
            request["_meta"][QUESTIONS_META][0]["options"][0]["description"],
            "One file, no server"
        );
    }

    #[tokio::test]
    async fn an_answer_goes_back_as_lines_and_a_facts_block() {
        let (tool, host) = tool(Ok(json!({"action": "accept", "content": {
            "q1": "Postgres", "q2": ["API", "a TUI too"]}})));
        let result = tool
            .execute("c1", args(), CancellationToken::new(), sink())
            .await
            .unwrap();
        assert_eq!(
            text(&result),
            "The user answered:\n\"Which database?\" = \"Postgres\"\n\"Which parts?\" = \"API, a TUI too\""
        );
        assert_eq!(result.details["answers"]["q2"], json!(["API", "a TUI too"]));
        assert_eq!(
            result.details["blocks"][0]["items"][0],
            json!({"label": "Database", "value": "Postgres"})
        );
        assert_eq!(
            host.sent
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref()
                .unwrap()["toolCallId"],
            "c1"
        );
    }

    #[tokio::test]
    async fn a_closed_or_unshown_question_says_so() {
        for reply in [
            Ok(json!({"action": "decline"})),
            Ok(json!({"action": "cancel"})),
        ] {
            let (tool, _) = tool(reply);
            let result = tool
                .execute("c1", args(), CancellationToken::new(), sink())
                .await
                .unwrap();
            assert_eq!(text(&result), NO_ANSWER);
        }
        let (tool, _) = tool(Err(None));
        let result = tool
            .execute("c1", args(), CancellationToken::new(), sink())
            .await
            .unwrap();
        assert_eq!(text(&result), NOT_SHOWN);
    }

    #[test]
    fn asking_needs_no_permission() {
        let (tool, _) = tool(Err(None));
        assert!(ToolAnnotations::declares_harmless(
            tool.annotations().as_ref()
        ));
    }
}
