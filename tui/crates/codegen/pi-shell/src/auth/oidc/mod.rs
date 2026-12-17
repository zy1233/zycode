//! OIDC authentication: protocol, login, and refresh submodules.

pub(crate) mod protocol;

pub(crate) use protocol::enforce_login_principal;

pub(crate) use protocol::login_principal_policy;

pub(crate) use protocol::peek_access_token_principal_id;
