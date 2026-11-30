use super::mcp_common::configure;

pub async fn configure_mcp(
    selected_flags: Vec<String>,
    yes: bool,
    verify: bool,
    keep_builtin_tools: bool,
) {
    configure(selected_flags, yes, verify, keep_builtin_tools).await;
}
