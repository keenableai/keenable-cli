use super::mcp_common::configure;

pub async fn configure_mcp(selected_flags: Vec<String>, yes: bool, keep_builtin_search: bool) {
    configure(selected_flags, yes, keep_builtin_search).await;
}
