-- Filters an AI agent made (MCP `filters.write`, docs/mcp.md): agents may
-- change or delete only these, never the user's own. Filters kept on the
-- mail server (SIEVE_SCRIPT) carry the mark in the script instead
-- (a `# rave:agent` comment before the rule).
ALTER TABLE filter_rules ADD COLUMN agent INTEGER NOT NULL DEFAULT 0;
