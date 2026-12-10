//! The pydantic models of the `pi-python` coding tools (`ReadParams`, `BashParams`, ...), with
//! the same names, fields, kinds and defaults. Each tool checks its arguments with its model
//! before the hooks and the tool see them (plan section 6 item 1).

use zycode_safety::pydantic::{Field, Kind, Model};

/// `ReadParams` of `pi_agent_core/coding_tools/read.py`.
pub static READ: Model = Model {
    name: "ReadParams",
    fields: &[
        Field::required("path", Kind::Str),
        Field::optional("offset", Kind::Int),
        Field::optional("limit", Kind::Int),
    ],
};

/// `BashParams` of `pi_agent_core/coding_tools/bash.py`.
pub static BASH: Model = Model {
    name: "BashParams",
    fields: &[
        Field::required("command", Kind::Str),
        Field::optional("timeout", Kind::Float),
    ],
};

/// `EditReplacement` of `pi_agent_core/coding_tools/edit.py`.
pub static EDIT_REPLACEMENT: Model = Model {
    name: "EditReplacement",
    fields: &[
        Field::required("oldText", Kind::Str),
        Field::required("newText", Kind::Str),
    ],
};

/// `EditParams` of `pi_agent_core/coding_tools/edit.py`.
pub static EDIT: Model = Model {
    name: "EditParams",
    fields: &[
        Field::required("path", Kind::Str),
        Field::required("edits", Kind::List(&Kind::Model(&EDIT_REPLACEMENT))),
    ],
};

/// `WriteParams` of `pi_agent_core/coding_tools/write.py`.
pub static WRITE: Model = Model {
    name: "WriteParams",
    fields: &[
        Field::required("path", Kind::Str),
        Field::required("content", Kind::Str),
    ],
};

/// `GrepParams` of `pi_agent_core/coding_tools/grep.py`.
pub static GREP: Model = Model {
    name: "GrepParams",
    fields: &[
        Field::required("pattern", Kind::Str),
        Field::optional("path", Kind::Str),
        Field::optional("glob", Kind::Str),
        Field::optional("ignoreCase", Kind::Bool),
        Field::optional("literal", Kind::Bool),
        Field::optional("context", Kind::Int),
        Field::optional("limit", Kind::Int),
    ],
};

/// `FindParams` of `pi_agent_core/coding_tools/find.py`.
pub static FIND: Model = Model {
    name: "FindParams",
    fields: &[
        Field::required("pattern", Kind::Str),
        Field::optional("path", Kind::Str),
        Field::optional("limit", Kind::Int),
    ],
};

/// `LsParams` of `pi_agent_core/coding_tools/ls.py`.
pub static LS: Model = Model {
    name: "LsParams",
    fields: &[
        Field::optional("path", Kind::Str),
        Field::optional("limit", Kind::Int),
    ],
};
