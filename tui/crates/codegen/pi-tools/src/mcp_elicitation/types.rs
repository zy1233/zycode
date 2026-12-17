use serde_json::Value;


/// Per-mode fields of an elicitation request, internally tagged with the
/// wire `mode` key ("form" / "url") so a request can never carry a mode
/// with the wrong companion fields. Flattened into [`McpElicitExtRequest`],
/// keeping the flat top-level camelCase wire shape.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum McpElicitModeFields {
    Form {
        // Optional: clients default a missing schema to an empty form.
        #[serde(
            rename = "requestedSchema",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        requested_schema: Option<Value>,
    },
    Url {
        url: String,
        #[serde(rename = "elicitationId")]
        elicitation_id: String,
    },
}

impl McpElicitModeFields {}




#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum McpElicitExtResponse {
    Accept {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<Value>,
    },
    Decline,
    Cancel,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;





    #[test]
    fn response_accept_with_content() {
        let resp = McpElicitExtResponse::Accept {
            content: Some(json!({"email": "a@b.com"})),
        };
        let v = serde_json::to_value(&resp).unwrap();
        assert_eq!(v["outcome"], "accept");
        assert_eq!(v["content"]["email"], "a@b.com");
        let back: McpElicitExtResponse = serde_json::from_value(v).unwrap();
        assert!(matches!(back, McpElicitExtResponse::Accept { .. }));
    }

    #[test]
    fn response_decline_and_cancel() {
        for resp in [McpElicitExtResponse::Decline, McpElicitExtResponse::Cancel] {
            let json = serde_json::to_string(&resp).unwrap();
            let back: McpElicitExtResponse = serde_json::from_str(&json).unwrap();
            match (&resp, &back) {
                (McpElicitExtResponse::Decline, McpElicitExtResponse::Decline) => {}
                (McpElicitExtResponse::Cancel, McpElicitExtResponse::Cancel) => {}
                _ => panic!("mismatch: {json}"),
            }
        }
    }
}
