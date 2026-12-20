//! MCP endpoint exposing sandbox CRUD tools over a project's mock dataset, plus the
//! deterministic Agent-Readiness Audit.

pub mod audit;
pub mod server;

pub use audit::{AuditCheck, AuditFinding, AuditReport, audit_blueprint};
pub use server::{
    INSTRUCTIONS, McpResponse, PROTOCOL_VERSION, SERVER_NAME, handle_post, tools_for_blueprint,
};
