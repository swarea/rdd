#!/usr/bin/env python3
"""Exercise the outcome pilot with a deterministic loopback Claude provider.

The configurations study compares fixed, session-sampled, and request-sampled
model choices with fixed Direct guidance. The strategies study holds the model
and compares independent strategy draws with a dealt deck over the requests of
one native conversation.
"""

import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import random
import subprocess
import sys
import tempfile
import threading
import time


MODELS = ("haiku", "sonnet")
ARMS = ("fixed-haiku", "fixed-sonnet", "session", "request")
STRATEGY_ARMS = ("independent", "deck")
# Two cards over two requests: a deck always shows both, independent draws
# repeat one with probability 1/2.
CARDS = (
    {"name": "Direct", "guidance": "Use the most straightforward implementation path."},
    {"name": "Careful", "guidance": "Check edge cases and failure paths before finishing."},
)


@dataclass(frozen=True)
class Task:
    name: str
    initial: str
    requests: tuple[str, str]
    patches: tuple[str, str]
    checks: tuple[str, str]

    def revision(self):
        contents = (self.initial, self.requests, self.patches, self.checks)
        return hashlib.sha256(json.dumps(contents).encode()).hexdigest()


TASKS = (
    Task(
        "slug",
        "def value(title):\n    return title\n",
        ("Normalize a title into a lowercase hyphen-separated slug.",
         "Return 'untitled' when the input has no words."),
        ('def value(title):\n    return "-".join(title.lower().split())\n',
         'def value(title):\n    return "-".join(title.lower().split()) or "untitled"\n'),
        ('assert value("  A   New Title ") == "a-new-title"',
         'assert value("  A   New Title ") == "a-new-title"\nassert value("  ") == "untitled"'),
    ),
    Task(
        "inventory",
        "def value(rows):\n    return dict(rows)\n",
        ("Add duplicate inventory entries together per item.",
         "Omit entries whose net amount is zero or negative."),
        ("def value(rows):\n    totals = {}\n    for name, amount in rows:\n"
         "        totals[name] = totals.get(name, 0) + amount\n    return totals\n",
         "def value(rows):\n    totals = {}\n    for name, amount in rows:\n"
         "        totals[name] = totals.get(name, 0) + amount\n"
         "    return {name: total for name, total in totals.items() if total > 0}\n"),
        ('assert value([("pear", 1), ("pear", 2)]) == {"pear": 3}',
         'assert value([("pear", 1), ("pear", 2), ("kiwi", 0)]) == {"pear": 3}\n'
         'assert value([("pear", 1), ("pear", -5)]) == {}'),
    ),
)


def event(kind, **data):
    return f"event: {kind}\ndata: {json.dumps(dict(data, type=kind))}\n\n"


def request_step(messages):
    # Claude can append reminders after the user's text. Use the most
    # recent pilot prompt or fixture tool result in the native transcript.
    for message in reversed(messages):
        if message["role"] != "user":
            continue
        content = message["content"]
        blocks = content if isinstance(content, list) else [{"type": "text", "text": content}]
        for block in blocks:
            tool_id = block.get("tool_use_id", "")
            if block["type"] == "tool_result" and tool_id.startswith("toolu_pilot_"):
                _, _, step, tool, _ = tool_id.split("_", 4)
                return int(step), ("done" if tool == "write" or block.get("is_error") else "write"), True
        text = "\n".join(block.get("text", "") for block in blocks if block["type"] == "text")
        step = next((i for i in range(2) if f"RDD pilot step {i + 1}." in text), None)
        if step is not None:
            return step, "read", False
    return None, "done", False


class Provider(ThreadingHTTPServer):
    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.task = None
        self.workspace = None
        self.calls = []
        self.fail = False

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server_port}"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        if self.path.split("?")[0] != "/v1/messages":
            self.send_error(404)
            return
        size = int(self.headers.get("Content-Length", "0"))
        if size > 2 * 1024 * 1024:
            self.send_error(413)
            return
        request = json.loads(self.rfile.read(size))
        model = request["model"]
        effort = (request.get("output_config") or {}).get("effort")
        step, action, continuation = request_step(request["messages"])
        tools = {tool["name"] for tool in request.get("tools", [])}
        main = "Write" in tools and step is not None
        if main:
            # The card whose guidance the newest guided message carries; earlier
            # cards stay in the transcript's history.
            guided = []
            for message in reversed(request["messages"]):
                text = json.dumps(message.get("content", ""))
                if "RDD approach for this request." in text:
                    guided = [card["name"] for card in CARDS if card["guidance"] in text]
                    break
            self.server.calls.append({"model": model, "effort": effort, "continuation": continuation,
                                      "guidance": guided})
        if main and self.server.fail:
            self.reply(400, "application/json", json.dumps({
                "type": "error", "error": {"type": "invalid_request_error", "message": "RDD pilot injected failure"}
            }))
            return

        tool = action.title() if main and action in ("read", "write") else None
        sequence = len(self.server.calls)
        usage = {"input_tokens": 16, "output_tokens": 1}
        message = {"id": f"msg_pilot_{sequence}", "type": "message", "role": "assistant",
                   "model": model, "content": [], "stop_reason": None, "stop_sequence": None,
                   "usage": usage}
        if tool:
            block = {"type": "tool_use", "id": f"toolu_pilot_{step}_{action}_{sequence}",
                     "name": tool, "input": {}}
            arguments = {"file_path": str(self.server.workspace / "solution.py")}
            if action == "write":
                arguments["content"] = self.server.task.patches[step]
            delta = {"type": "input_json_delta", "partial_json": json.dumps(arguments)}
        else:
            block = {"type": "text", "text": ""}
            delta = {"type": "text_delta", "text": "Fixture step complete."}
        reason = "tool_use" if tool else "end_turn"
        if not request.get("stream"):
            message.update(content=[{"type": "text", "text": "Fixture step complete."}], stop_reason="end_turn")
            self.reply(200, "application/json", json.dumps(message))
            return
        self.reply(200, "text/event-stream", "".join((
            event("message_start", message=message),
            event("content_block_start", index=0, content_block=block),
            event("content_block_delta", index=0, delta=delta),
            event("content_block_stop", index=0),
            event("message_delta", delta={"stop_reason": reason, "stop_sequence": None}, usage={"output_tokens": 4}),
            event("message_stop"),
        )))

    def reply(self, status, content_type, payload):
        payload = payload.encode()
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        try:
            self.wfile.write(payload)
        except (BrokenPipeError, ConnectionResetError):
            pass


def version(command):
    return subprocess.run([command, "--version"], capture_output=True, text=True, check=True, timeout=10).stdout.strip()


def read_result(stdout):
    for line in reversed(stdout.splitlines()):
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if isinstance(row, dict) and row.get("type") == "result":
            return row
    return {}


def environment(args, provider, root):
    """A scratch Claude Code environment: the loopback fixture, or the real
    provider with only the API key the caller exported."""
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("ANTHROPIC_", "CLAUDE_", "RDD_"))}
    env.update(CLAUDE_CONFIG_DIR=str(root / "claude"), RDD_STATE_DIR=str(root / "journal"),
               CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", DISABLE_AUTOUPDATER="1")
    if args.provider == "anthropic":
        env["ANTHROPIC_API_KEY"] = os.environ["ANTHROPIC_API_KEY"]
    else:
        env.update(ANTHROPIC_BASE_URL=provider.url, ANTHROPIC_API_KEY="loopback-fixture")
    return env


def execute(args, provider, task, arm, seeds, row):
    with tempfile.TemporaryDirectory(prefix="rdd-pilot-") as scratch:
        root = Path(scratch).resolve()
        workspace = root / "checkout"
        workspace.mkdir()
        (workspace / "solution.py").write_text(task.initial, encoding="utf-8")
        provider.task, provider.workspace, provider.calls = task, workspace, []
        # Supply the local provider explicitly and omit inherited Anthropic
        # credentials, setup variables and session settings.
        env = environment(args, provider, root)
        native_id = None
        fixed = arm.removeprefix("fixed-") if arm.startswith("fixed-") else None
        journal = root / "journal" / "decisions.jsonl"
        for index, prompt in enumerate(task.requests):
            start_call = len(provider.calls)
            request_started = time.monotonic()
            cmd = [args.rdd, "run", "claude", "--headless", "--strategy", "direct", "--seed", str(seeds[index])]
            if native_id:
                cmd.extend(("--resume", native_id))
            for model in (fixed,) if fixed else MODELS:
                cmd.extend(("--model", model))
            cmd.extend(("--prompt", f"RDD pilot step {index + 1}. Update solution.py. {prompt}",
                        "--", "--output-format", "stream-json", "--verbose", "--tools", "Read,Write",
                        "--allowedTools", "Read,Write"))
            turn = {"seed": seeds[index]}
            row["requests"].append(turn)
            try:
                output = subprocess.run(cmd, cwd=workspace, env=env, capture_output=True, text=True,
                                        encoding="utf-8", timeout=args.timeout)
            except subprocess.TimeoutExpired:
                turn["status"] = "timeout"
                return "timeout"
            finally:
                turn["duration_ms"] = round((time.monotonic() - request_started) * 1000)
                turn["observed"] = provider.calls[start_call:]
            native = read_result(output.stdout)
            if journal.exists():
                records = [json.loads(line) for line in journal.read_text(encoding="utf-8").splitlines()]
                if len(records) > index:
                    selected = records[index]["selection"]
                    turn["requested"] = {key: selected[key] for key in ("model", "effort") if key in selected}
            turn["usage"] = {key: value for key, value in (native.get("usage") or {}).items()
                             if isinstance(value, (int, float))}
            if output.returncode or native.get("is_error") or not native.get("session_id"):
                return "native_error"
            if native_id and native_id != native["session_id"]:
                return "session_changed"
            native_id = native["session_id"]
            if arm == "session":
                fixed = turn.get("requested", {}).get("model")
                if not fixed:
                    return "missing_decision"

            # Keep the scoring program outside the checkout the agent edits.
            score = subprocess.run([sys.executable, "-I", "-c",
                                    "import runpy, sys\n"
                                    "value = runpy.run_path(sys.argv[1])['value']\n" + task.checks[index],
                                    str(workspace / "solution.py")],
                                   cwd=root, capture_output=True, timeout=args.timeout)
            turn["passed"] = score.returncode == 0
        row["passed"] = all(turn["passed"] for turn in row["requests"])
        return "completed"


def converse(args, provider, task, arm, row):
    """One native conversation: the request module draws a strategy for each
    prompt, independently or from a deck, while the model and effort stay
    fixed."""
    with tempfile.TemporaryDirectory(prefix="rdd-pilot-") as scratch:
        root = Path(scratch).resolve()
        workspace = root / "checkout"
        workspace.mkdir()
        (workspace / "solution.py").write_text(task.initial, encoding="utf-8")
        provider.task, provider.workspace, provider.calls = task, workspace, []
        env = environment(args, provider, root)
        settings = root / "claude" / "settings.json"
        subprocess.run([args.rdd, "integrate", "claude", "install", "--settings", str(settings)],
                       env=env, capture_output=True, check=True, timeout=args.timeout)
        # One candidate with one effort: only the strategy is drawn.
        (root / "claude" / "rdd.json").write_text(json.dumps({
            "requests": "sample", "models": [{"model": args.model, "efforts": [args.effort]}],
            "request_strategies": True, "strategy_deck": arm == "deck", "strategies": list(CARDS),
        }), encoding="utf-8")
        journal = root / "journal" / "decisions.jsonl"
        command = ["claude", "-p", "--input-format", "stream-json", "--output-format", "stream-json",
                   "--verbose", "--tools", "Read,Write", "--allowedTools", "Read,Write"]
        if args.max_budget_usd is not None:
            # Claude Code stops the conversation once its own cost estimate
            # passes this; the model call that crosses it still completes.
            command += ["--max-budget-usd", str(args.max_budget_usd)]
        child = subprocess.Popen(command, cwd=workspace, env=env, stdin=subprocess.PIPE,
                                 stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                 text=True, encoding="utf-8")
        # A reader thread keeps the deadline effective when the host stalls.
        lines = queue.Queue()

        def pump():
            for line in child.stdout:
                lines.put(line)
            lines.put(None)

        threading.Thread(target=pump, daemon=True).start()
        status = "completed"
        try:
            for index, prompt in enumerate(task.requests):
                start_call = len(provider.calls)
                started = time.monotonic()
                started_ms = time.time() * 1000
                turn = {}
                row["requests"].append(turn)
                child.stdin.write(json.dumps({"type": "user", "message": {"role": "user", "content":
                    f"RDD pilot step {index + 1}. Update solution.py. {prompt}"}}) + "\n")
                child.stdin.flush()
                result, models = None, set()
                deadline = started + args.timeout
                # Checked on every line, so a host that keeps writing without
                # finishing the request still meets the deadline.
                while result is None and time.monotonic() < deadline:
                    try:
                        line = lines.get(timeout=max(0.0, deadline - time.monotonic()))
                    except queue.Empty:
                        break
                    if line is None:
                        break
                    try:
                        event_row = json.loads(line)
                    except ValueError:
                        continue
                    if not isinstance(event_row, dict):
                        continue
                    if event_row.get("type") == "assistant":
                        # The model Claude Code reports for each response.
                        models.add((event_row.get("message") or {}).get("model"))
                    if event_row.get("type") == "result":
                        result = event_row
                turn["duration_ms"] = round((time.monotonic() - started) * 1000)
                turn["host_models"] = sorted(model for model in models if model)
                # An exact model ID is a claim about the version that ran:
                # every response must report it. An alias makes no claim.
                if exact_model(args.model):
                    turn["model_verified"] = bool(turn["host_models"]) and all(
                        model == args.model for model in turn["host_models"])
                if args.provider == "loopback":
                    turn["observed"] = provider.calls[start_call:]
                # The module's record for this request: written between the
                # prompt's submission and its result.
                records = [json.loads(line) for line in journal.read_text(encoding="utf-8").splitlines()] \
                    if journal.exists() else []
                own = [record for record in records if record.get("event") == "request"
                       and record.get("time_ms", 0) >= started_ms]
                if own:
                    turn["requested"] = own[0].get("selection", {})
                    turn["strategy_seed"] = own[0].get("seed")
                if result is None:
                    status = "timeout" if time.monotonic() >= deadline else "ended"
                    turn["status"] = status
                    return status
                turn["usage"] = {key: value for key, value in (result.get("usage") or {}).items()
                                 if isinstance(value, (int, float))}
                if isinstance(result.get("total_cost_usd"), (int, float)):
                    turn["cost_usd"] = result["total_cost_usd"]
                if result.get("is_error"):
                    turn["status"] = result.get("subtype") or "native_error"
                    status = "native_error"
                    return status
                score = subprocess.run([sys.executable, "-I", "-c",
                                        "import runpy, sys\n"
                                        "value = runpy.run_path(sys.argv[1])['value']\n" + task.checks[index],
                                        str(workspace / "solution.py")],
                                       cwd=root, capture_output=True, timeout=args.timeout)
                turn["passed"] = score.returncode == 0
        finally:
            child.stdin.close()
            # A stalled host is stopped at once; a finished one may exit.
            if status == "timeout":
                child.kill()
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
            cards = [turn.get("requested", {}).get("strategy") for turn in row["requests"]]
            row["cards"] = cards
            row["distinct_cards"] = len({card for card in cards if card})
        row["passed"] = all(turn.get("passed") for turn in row["requests"])
        return status


def trial(args, task, arm, seeds, row, fail):
    with Provider() as provider:
        provider.fail = fail
        worker = threading.Thread(target=provider.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        worker.start()
        try:
            if args.study == "strategies":
                return converse(args, provider, task, arm, row)
            return execute(args, provider, task, arm, seeds, row)
        finally:
            provider.shutdown()
            worker.join()


def exact_model(model):
    """Whether a model name is an exact ID rather than a Claude Code alias."""
    return model not in ("haiku", "sonnet", "opus", "fable") and any(c.isdigit() for c in model)


def plan(args):
    arms = STRATEGY_ARMS if args.study == "strategies" else ARMS
    trials = args.replicates * len(TASKS) * len(arms)
    requests = trials * 2
    print(f"study {args.study}: {len(arms)} arms x {len(TASKS)} tasks x {args.replicates} replicates"
          f" = {trials} trials, {requests} user requests")
    if args.study == "strategies":
        print(f"model {args.model}, effort {args.effort}, cards {', '.join(card['name'] for card in CARDS)}")
        if exact_model(args.model):
            print(f"each response must report {args.model}; others mark the request unverified")
        else:
            print(f"{args.model} is an alias Claude Code resolves; pass an exact ID to pin the version")
    else:
        print(f"models {', '.join(MODELS)}, fixed Direct strategy")
    # The fixture answers each request in three model calls: read, write,
    # and reply. A real model chooses its own number of calls.
    print(f"fixture flow: {requests * 3} model calls; a real model may make more or fewer")
    if args.provider == "anthropic":
        print("provider: Anthropic API, billed to ANTHROPIC_API_KEY")
        if args.max_budget_usd is not None and args.study == "strategies":
            print(f"spending stop: ${args.max_budget_usd:.2f} per trial by Claude Code's own estimate;"
                  f" work already under way can pass it, so ${trials * args.max_budget_usd:.2f}"
                  f" across {trials} trials is a target, not a cap")
        else:
            print("no spending stop: pass --max-budget-usd to have Claude Code stop each trial")
        print("--confirm-requests confirms user requests, not model calls, tokens, or cost")
    else:
        print("provider: deterministic loopback fixture")
    return requests


def run(args):
    if args.plan:
        plan(args)
        return
    rng = random.Random(args.seed)
    rdd_version, claude_version = version(args.rdd), version("claude")
    results = Counter()
    unverified = 0
    with args.output.open("x", encoding="utf-8") as evidence:
        for replicate in range(args.replicates):
            for task in TASKS:
                order = list(STRATEGY_ARMS if args.study == "strategies" else ARMS)
                rng.shuffle(order)
                for index, arm in enumerate(order):
                    seeds = [rng.getrandbits(64) for _ in task.requests]
                    # The order seed randomizes trial order and request seeds;
                    # the native module draws strategies with its own entropy
                    # and records each draw's seed per request.
                    row = {"task": task.name, "revision": task.revision(), "arm": arm,
                           "order_seed": args.seed, "replicate": replicate, "order": index,
                           "harness": claude_version, "rdd": rdd_version,
                           "provider": "anthropic" if args.provider == "anthropic" else "deterministic-loopback",
                           "study": args.study,
                           "strategy": "Direct" if args.study == "configurations" else arm,
                           "requests": [], "passed": None}
                    started = time.monotonic()
                    try:
                        row["status"] = trial(args, task, arm, seeds, row, args.inject_failure and not results)
                    except KeyboardInterrupt:
                        row["status"] = "interrupted"
                        raise
                    except subprocess.TimeoutExpired:
                        row["status"] = "score_timeout"
                    except OSError:
                        row["status"] = "trial_error"
                    finally:
                        row["duration_ms"] = round((time.monotonic() - started) * 1000)
                        evidence.write(json.dumps(row) + "\n")
                        evidence.flush()
                    outcome = row["status"]
                    if outcome == "completed":
                        outcome = "passed" if row["passed"] else "failed_tests"
                    results[arm, outcome] += 1
                    unverified += sum(1 for turn in row["requests"] if turn.get("model_verified") is False)
    for (arm, outcome), count in sorted(results.items()):
        print(f"{arm:14} {outcome:14} {count}")
    if unverified:
        print(f"{unverified} requests reported a model other than {args.model}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rdd", type=lambda value: str(Path(value).resolve()), required=True)
    parser.add_argument("--output", type=Path, help="new JSONL evidence file")
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--replicates", type=int, default=1)
    parser.add_argument("--timeout", type=float, default=60.0)
    parser.add_argument("--inject-failure", action="store_true", help="fail the first trial at the fixture provider")
    parser.add_argument("--study", choices=("configurations", "strategies"), default="configurations")
    parser.add_argument("--model", default="sonnet",
                        help="the held model in the strategies study; an exact ID pins its version")
    parser.add_argument("--effort", default="medium", choices=("low", "medium", "high", "xhigh", "max"),
                        help="the held effort in the strategies study")
    parser.add_argument("--max-budget-usd", type=float,
                        help="Claude Code's per-conversation spending stop for each trial")
    parser.add_argument("--plan", action="store_true", help="print the trials and requests, then stop")
    parser.add_argument("--provider", choices=("loopback", "anthropic"), default="loopback")
    parser.add_argument("--confirm-requests", type=int, help="the planned request count of a paid run")
    args = parser.parse_args()
    if args.replicates < 1 or args.timeout <= 0:
        parser.error("replicates and timeout must be positive")
    if not args.plan and args.output is None:
        parser.error("--output is required unless --plan is given")
    if args.provider == "anthropic" and not args.plan:
        # A paid run states its size before it starts.
        if "ANTHROPIC_API_KEY" not in os.environ:
            parser.error("--provider anthropic reads ANTHROPIC_API_KEY from the environment")
        planned = args.replicates * len(TASKS) * len(STRATEGY_ARMS if args.study == "strategies" else ARMS) * 2
        if args.confirm_requests != planned:
            parser.error(f"this run sends {planned} requests; pass --confirm-requests {planned} to start it")
    run(args)
