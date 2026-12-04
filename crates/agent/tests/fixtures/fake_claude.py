#!/usr/bin/env python3
"""A stand-in for `claude -p` speaking stream-json and the SDK control protocol.

Script: handshake, one prompt, a permission mode switch, an effort switch; edits hello.txt
through Yaat's MCP tool, asks permission for Bash with a suggested rule,
echoes the decision and whether the rule came back to be saved, starts a background task, ends the
turn; later finishes the task (a second turn), then exits on stdin EOF."""
import json, sys, time

def out(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()

effort = "medium"

def read():
    """The next message, after answering any settings requests before it."""
    global effort
    while True:
        line = sys.stdin.readline()
        if not line:
            return None
        m = json.loads(line)
        sub = m.get("request", {}).get("subtype") if m.get("type") == "control_request" else None
        if sub == "apply_flag_settings":
            effort = m["request"]["settings"]["effortLevel"]
            out({"type": "control_response", "response": {"subtype": "success", "request_id": m["request_id"], "response": {}}})
        elif sub == "get_settings":
            out({"type": "control_response", "response": {"subtype": "success", "request_id": m["request_id"],
                "response": {"effective": {}, "sources": [], "applied": {"model": "fake", "effort": effort}}}})
        else:
            return m

def control(req_id, request):
    out({"type": "control_request", "request_id": req_id, "request": request})
    while True:
        m = read()
        if m is None: sys.exit(3)
        if m.get("type") == "control_response" and m["response"]["request_id"] == req_id:
            return m["response"]

args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.311 (Claude Code)")
    sys.exit(0)
assert "--permission-prompt-tool" in args and args[args.index("--permission-prompt-tool") + 1] == "stdio", args
# Edit and Write stay on: their calls are aliased to Yaat's tools.
assert args[args.index("--disallowedTools") + 1] == "MultiEdit,NotebookEdit", args
assert args[args.index("--effort") + 1] == "high", args

init = read()
assert init["request"]["subtype"] == "initialize" and init["request"]["sdkMcpServers"] == ["yaat"], init
assert init["request"]["toolAliases"] == {"Edit": "mcp__yaat__edit_file", "Write": "mcp__yaat__write_file"}, init
out({"type": "control_response", "response": {"subtype": "success", "request_id": init["request_id"], "response": {}}})

user = read()
assert user["type"] == "user", user
mode = read()
assert mode["request"]["subtype"] == "set_permission_mode", mode
out({"type": "control_response", "response": {"subtype": "success", "request_id": mode["request_id"], "response": {"mode": mode["request"]["mode"]}}})
out({"type": "system", "subtype": "init", "session_id": "s1", "model": "fake", "permissionMode": "default", "tools": ["Bash"], "slash_commands": []})
r = control("c1", {"subtype": "mcp_message", "server_name": "yaat", "message": {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
    "params": {"name": "edit_file", "arguments": {"file_path": "hello.txt", "old_string": "hello", "new_string": "bye"}, "_meta": {"claudecode/toolUseId": "toolu_1"}}}})
edit_text = r["response"]["mcp_response"]["result"]["content"][0]["text"]
out({"type": "user", "parent_tool_use_id": None, "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": edit_text}]}})
suggestion = {"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "ls"}], "behavior": "allow", "destination": "localSettings"}
r = control("c2", {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "ls"}, "tool_use_id": "toolu_2", "permission_suggestions": [suggestion]})
saved = r["response"].get("updatedPermissions") == [suggestion]
out({"type": "assistant", "parent_tool_use_id": None, "message": {"content": [{"type": "text", "text": "decision=" + r["response"]["behavior"] + " cmd=" + r["response"]["updatedInput"]["command"] + " saved=" + str(saved)}]}})
out({"type": "system", "subtype": "background_tasks_changed", "tasks": [{"task_id": "b1", "task_type": "local_bash", "description": "sleep"}]})
out({"type": "result", "subtype": "success", "is_error": False, "total_cost_usd": 0.01, "duration_ms": 5, "num_turns": 1})

time.sleep(0.3)  # the host has asked to shut down by now; it must keep stdin open
out({"type": "system", "subtype": "task_notification", "task_id": "b1", "status": "completed", "summary": "done"})
out({"type": "system", "subtype": "background_tasks_changed", "tasks": []})
out({"type": "result", "subtype": "success", "is_error": False, "total_cost_usd": 0.02, "duration_ms": 5, "num_turns": 1})
while read() is not None:
    pass
sys.exit(0)
