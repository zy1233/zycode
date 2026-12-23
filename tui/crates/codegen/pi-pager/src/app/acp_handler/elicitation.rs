//! The agent's form question (`ask_user_question`, ACP `session/elicitation`): the question
//! view answers it. The request reaches the pager as the extension request
//! `pi/elicitation` (`backend::in_process::ELICITATION_EXT`); design
//! `docs/specs/2026-12-22-structured-questions.md`.
//!
//! The questions come from `_meta["pi/questions"]` (zycode's agents put the headers and the
//! descriptions of the options there), else from the form's schema. The answer goes back as the
//! ACP result: `accept` with one value for each property (a label, the typed text for
//! "Other", or a list for a multiple choice), or `cancel`.

use agent_client_protocol as acp;
use pi_tools::implementations::grok_build::ask_user_question::{
    AskUserQuestionExtResponse, AskUserQuestionMode, Question, QuestionOption,
};
use serde_json::{Map, Value, json};

use super::routing::find_session_match;
use crate::app::app_view::AppView;
use crate::views::question_view::QuestionViewState;

/// The `_meta` key of the request with the questions as the agent's tool has them.
const QUESTIONS_META: &str = "pi/questions";

/// One question of the form: its property's key, and how the question view shows it.
#[derive(Debug, Clone)]
pub(crate) struct FormQuestion {
    pub key: String,
    pub question: Question,
}

fn option(label: &str, description: &str) -> QuestionOption {
    QuestionOption {
        label: label.to_string(),
        description: description.to_string(),
        preview: None,
        id: None,
    }
}

/// The choices of a property: `oneOf`/`anyOf` items `{const, title}` or an `enum` list, for a
/// string or the items of an array.
fn choices(schema: &Value) -> Vec<String> {
    let items = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array);
    if let Some(items) = items {
        return items
            .iter()
            .filter_map(|i| {
                i.get("title")
                    .or_else(|| i.get("const"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
    }
    schema
        .get("enum")
        .and_then(Value::as_array)
        .map(|e| {
            e.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The questions of a request, in the form's order (`required`, then the other properties);
/// `None` when the form has no question that the view can show.
pub(crate) fn questions_from_request(params: &Value) -> Option<Vec<FormQuestion>> {
    let schema = params.get("requestedSchema")?;
    let properties = schema.get("properties").and_then(Value::as_object)?;
    let mut keys: Vec<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter_map(|k| k.as_str().map(str::to_string))
                .filter(|k| properties.contains_key(k))
                .collect()
        })
        .unwrap_or_default();
    for key in properties.keys() {
        if !keys.contains(key) {
            keys.push(key.clone());
        }
    }
    let ours = params
        .pointer(&format!("/_meta/{}", QUESTIONS_META.replace('/', "~1")))
        .and_then(Value::as_array);
    let mut questions = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        let property = &properties[key];
        // zycode's own tool: the questions as the model wrote them, in the same order.
        let from_meta = ours.and_then(|q| q.get(i)).and_then(|q| {
            let options: Vec<QuestionOption> = q
                .get("options")?
                .as_array()?
                .iter()
                .filter_map(|o| {
                    Some(option(
                        o.get("label")?.as_str()?,
                        o.get("description").and_then(Value::as_str).unwrap_or(""),
                    ))
                })
                .collect();
            Some(Question {
                question: q.get("question")?.as_str()?.to_string(),
                id: Some(key.clone()),
                options,
                multi_select: Some(q.get("multiSelect").and_then(Value::as_bool) == Some(true)),
            })
        });
        let question = match from_meta {
            Some(q) => q,
            None => {
                let multi = property.get("type").and_then(Value::as_str) == Some("array");
                let source = if multi {
                    property.get("items").unwrap_or(&Value::Null)
                } else {
                    property
                };
                let text = property
                    .get("title")
                    .or_else(|| property.get("description"))
                    .and_then(Value::as_str)
                    .unwrap_or(key);
                Question {
                    question: text.to_string(),
                    id: Some(key.clone()),
                    options: choices(source).iter().map(|c| option(c, "")).collect(),
                    multi_select: Some(multi),
                }
            }
        };
        questions.push(FormQuestion {
            key: key.clone(),
            question,
        });
    }
    (!questions.is_empty()).then_some(questions)
}

/// The ACP result for the view's answer.
pub(crate) fn result_from_answer(
    answer: &AskUserQuestionExtResponse,
    questions: &[FormQuestion],
) -> Value {
    let AskUserQuestionExtResponse::Accepted {
        answers,
        annotations,
    } = answer
    else {
        return json!({"action": "cancel"});
    };
    let mut content = Map::new();
    for q in questions {
        let text = &q.question.question;
        let notes = annotations
            .as_ref()
            .and_then(|a| a.get(text))
            .and_then(|a| a.notes.clone())
            .filter(|n| !n.trim().is_empty());
        let mut values: Vec<String> = answers
            .get(text)
            .map(|labels| labels.iter().filter(|l| *l != "Other").cloned().collect())
            .unwrap_or_default();
        if q.question.multi_select == Some(true) {
            if let Some(notes) = notes {
                values.push(notes);
            }
            if !values.is_empty() {
                content.insert(q.key.clone(), json!(values));
            }
        } else if let Some(value) = notes.or_else(|| values.into_iter().next()) {
            content.insert(q.key.clone(), json!(value));
        }
    }
    json!({"action": "accept", "content": content})
}

fn send(ext: pi_acp_lib::AcpArgs<acp::ExtRequest>, result: &Value) {
    let raw = serde_json::value::to_raw_value(result).expect("a JSON value serializes");
    ext.response_tx
        .send(Ok(acp::ExtResponse::new(raw.into())))
        .ok();
}

/// Open the question view for the request, on the session's agent. A request for no known
/// session, with no question, or while the agent shows another question is closed (`cancel`):
/// the tool tells the model that the user did not answer.
pub(super) fn handle_elicitation(
    ext: pi_acp_lib::AcpArgs<acp::ExtRequest>,
    app: &mut AppView,
) -> bool {
    let params: Value = serde_json::from_str(ext.request.params.get()).unwrap_or(Value::Null);
    let session = params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(|s| acp::SessionId::new(s.to_string()));
    let questions = questions_from_request(&params);
    let agent_id = session.as_ref().and_then(|s| find_session_match(app, s));
    let (Some(questions), Some(agent_id)) = (questions, agent_id) else {
        tracing::warn!("form question for no known session or with no question; closed");
        send(ext, &json!({"action": "cancel"}));
        return false;
    };
    let Some(agent) = app.agents.get_mut(&agent_id) else {
        send(ext, &json!({"action": "cancel"}));
        return false;
    };
    if agent.question_view.is_some() {
        tracing::warn!("form question while another question is open; closed");
        send(ext, &json!({"action": "cancel"}));
        return false;
    }
    let (view_tx, view_rx) = tokio::sync::oneshot::channel();
    let shown: Vec<Question> = questions.iter().map(|q| q.question.clone()).collect();
    let id = params
        .get("toolCallId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("elicitation-{}", uuid::Uuid::new_v4()));
    let stashed = agent.prompt.stash();
    agent.question_view = Some(QuestionViewState::with_response_tx(
        id,
        shown,
        stashed,
        Some(view_tx),
        AskUserQuestionMode::Default,
    ));
    agent.prompt.set_text("");
    // The view answers in its own form; the agent gets the ACP result. A view that goes with no
    // answer (the user quits) gives none: with `zypi attach` the question stays open in the
    // daemon, for the other clients and for the next attach.
    tokio::spawn(async move {
        let Ok(answer) = view_rx.await else {
            return;
        };
        let result = answer
            .ok()
            .and_then(|response| {
                serde_json::from_str::<AskUserQuestionExtResponse>(response.0.get()).ok()
            })
            .map(|answer| result_from_answer(&answer, &questions))
            .unwrap_or_else(|| json!({"action": "cancel"}));
        send(ext, &result);
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use indexmap::IndexMap;
    use pi_tools::implementations::grok_build::ask_user_question::QuestionAnnotation;
    use std::collections::HashMap;

    fn request() -> Value {
        json!({
            "sessionId": "s1",
            "toolCallId": "c1",
            "mode": "form",
            "message": "The agent asks 2 questions.",
            "requestedSchema": {"type": "object", "required": ["q1", "q2"], "properties": {
                "q1": {"type": "string", "title": "Which database?", "description": "Database",
                    "oneOf": [{"const": "SQLite", "title": "SQLite"}, {"const": "Postgres", "title": "Postgres"}]},
                "q2": {"type": "array", "title": "Which parts?", "description": "Parts",
                    "items": {"anyOf": [{"const": "API", "title": "API"}, {"const": "CLI", "title": "CLI"}]}},
            }},
            "_meta": {"pi/questions": [
                {"question": "Which database?", "header": "Database", "multiSelect": false, "options": [
                    {"label": "SQLite", "description": "One file"},
                    {"label": "Postgres", "description": "A server"}]},
                {"question": "Which parts?", "header": "Parts", "multiSelect": true, "options": [
                    {"label": "API", "description": ""}, {"label": "CLI", "description": ""}]},
            ]},
        })
    }

    #[test]
    fn the_questions_come_from_the_meta_with_their_descriptions() {
        let questions = questions_from_request(&request()).unwrap();
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].key, "q1");
        assert_eq!(questions[0].question.options[1].description, "A server");
        assert_eq!(questions[1].question.multi_select, Some(true));
    }

    #[test]
    fn a_form_of_another_agent_is_read_from_its_schema() {
        let mut other = request();
        other.as_object_mut().unwrap().remove("_meta");
        let questions = questions_from_request(&other).unwrap();
        assert_eq!(questions[0].question.question, "Which database?");
        assert_eq!(questions[0].question.options[0].label, "SQLite");
        assert_eq!(questions[1].question.options[1].label, "CLI");
        assert_eq!(questions[1].question.multi_select, Some(true));
    }

    #[test]
    fn the_answer_goes_back_as_values_and_other_as_the_typed_text() {
        let questions = questions_from_request(&request()).unwrap();
        let mut answers = IndexMap::new();
        answers.insert("Which database?".to_string(), vec!["Other".to_string()]);
        answers.insert("Which parts?".to_string(), vec!["API".to_string()]);
        let mut annotations = HashMap::new();
        annotations.insert(
            "Which database?".to_string(),
            QuestionAnnotation {
                preview: None,
                notes: Some("DuckDB".to_string()),
            },
        );
        let result = result_from_answer(
            &AskUserQuestionExtResponse::Accepted {
                answers,
                annotations: Some(annotations),
            },
            &questions,
        );
        assert_eq!(
            result,
            json!({"action": "accept", "content": {"q1": "DuckDB", "q2": ["API"]}})
        );
        assert_eq!(
            result_from_answer(&AskUserQuestionExtResponse::Cancelled, &questions),
            json!({"action": "cancel"})
        );
    }
}
