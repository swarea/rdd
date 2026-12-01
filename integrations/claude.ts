import type { Register } from "claude-code";

const installation = { program: "", profile: "" };

type Decision = {
  model: string;
  effort: "low" | "medium" | "high" | "xhigh" | "max" | null;
  seed?: string;
  dimensions?: unknown[];
};

type Settings = { model: string; effort?: string | number };
type Held = { decision: Decision; time: number; requests: number; native?: Settings };
type Turn = { held: Held; fresh: boolean; baseline?: Settings; overridden?: boolean };
type Activation = "default" | "on" | "off" | "once";

async function profileMode(read: () => Promise<string | undefined>) {
  const text = await read();
  if (text === undefined) return "native";
  try {
    const profile = JSON.parse(text);
    if (text.length > 65536 || !profile || typeof profile !== "object" || Array.isArray(profile)) return "invalid";
    if (profile.requests === undefined || profile.requests === "native") return "native";
    return profile.requests === "sample" ? "sample" : "invalid";
  } catch {
    return "invalid";
  }
}

function record(sessionId: () => Promise<string>, write: (input: string) => Promise<unknown>,
  state: string, decision?: Decision) {
  const time = Date.now();
  void sessionId().then((session) => write(JSON.stringify({
      v: 1, time_ms: time, host: "claude", event: "request", session, state,
      instrument: "reels",
      dimensions: state === "requested" ? decision?.dimensions ?? [] : [],
      selection: decision ? { model: decision.model, ...(decision.effort ? { effort: decision.effort } : {}) } : {},
      ...(state === "requested" && decision?.seed ? { seed: decision.seed } : {}),
  }))).catch(() => undefined);
}

export const register: Register = (on) => {
  let mode: Activation = "default";
  let held: Held | undefined;
  let reset = false;
  let firstRequest = true;
  const turns = new Map<string, Promise<Turn | undefined>>();

  on("session.start", async ($, e, next) => {
    if (e.isInteractive) {
      await $.command.register({
        name: "rdd",
        description: "Show or change Claude Code request sampling for this session",
        argumentHint: "on | off | once | pause | default",
      });
    }
    return next(e);
  });

  on("command.run", { command: "rdd" }, async ($, e, next) => {
    if (e.origin.kind !== "composer" && e.origin.kind !== "bridge") return next(e);
    const action = e.args.trim();
    const session = await $.session.id();
    if (action === "pause") {
      await $.env.set("RDD_CLAUDE_PAUSED_SESSION", session);
      record(async () => session, (stdin) =>
        $.process.run([installation.program, "__record"], { timeoutMs: 3000, stdin }), "native");
      return { text: "RDD paused for this conversation. Use /rdd default to restore the profile." };
    }
    const paused = await $.env.get("RDD_CLAUDE_PAUSED_SESSION") === session;
    if (paused && action !== "default") {
      return { text: "RDD is paused for this conversation. Use /rdd default to restore the profile." };
    }
    if (paused) {
      await $.env.set("RDD_CLAUDE_PAUSED_SESSION", undefined);
      reset = true;
    }
    if (action === "on" || action === "off" || action === "once" || action === "default") {
      if (mode !== action) {
        mode = action;
        reset = true;
      }
    } else if (action) {
      return { text: "Use /rdd [on|off|once|pause|default]." };
    }
    const profile = mode === "default" ? await profileMode(async () =>
      await $.fs.exists(installation.profile) ? $.fs.read(installation.profile, { length: 65537 }) : undefined
    ).catch(() => "invalid") : undefined;
    const summary = profile === "invalid" ? "has an unreadable or invalid profile"
      : profile === "sample" ? "is on by profile default"
      : profile === "native" ? "is off by profile default"
      : mode === "once" ? "is armed for one request" : `is ${mode}`;
    return { text: `RDD installed. Request sampling ${summary}.` };
  });

  on("turn.start", async ($, e, next) => {
    // Continuations without submitted text and the subagent loops stay native.
    if (e.agentId !== undefined || e.text === "") return next(e);
    const turnId = e.turnId;
    const existing = turns.get(turnId);
    if (existing) {
      await existing;
      return next(e);
    }
    if (reset) {
      held = undefined;
      reset = false;
    }
    const activation = mode;
    const previous = held;
    const initial = firstRequest;
    firstRequest = false;
    const draw = (async (): Promise<Turn | undefined> => {
      try {
        if (initial && await $.env.get("RDD_CLAUDE_INITIAL_DRAW") === "1") {
          await $.env.set("RDD_CLAUDE_INITIAL_DRAW", undefined);
          return;
        }
        if (activation === "off") return;
        const paused = await $.env.get("RDD_CLAUDE_PAUSED_SESSION");
        if (paused && paused === await $.session.id()) return;
        if (activation === "once") {
          mode = "off";
          reset = true;
        }
        // The profile can change at an independent request boundary.
        if (activation === "default" && await profileMode(async () =>
          await $.fs.exists(installation.profile) ? $.fs.read(installation.profile, { length: 65537 }) : undefined
        ) === "native") return;
        const maximum = await $.settings.read({ key: "maxEffortLevel" });
        const run = await $.process.run(
          [installation.program, "__claude-draw", installation.profile, "--session-policy"],
          {
            timeoutMs: 1500,
            stdin: JSON.stringify({
              force: activation !== "default",
              max_effort: typeof maximum === "string" ? maximum : undefined,
              requests_since: previous?.requests,
              elapsed_seconds: previous ? Math.max(0, Date.now() - previous.time) / 1000 : undefined,
              retained: previous ? { model: previous.decision.model, effort: previous.decision.effort } : undefined,
            }),
          },
        );
        if (!turns.has(turnId) || next.signal.aborted) return;
        if (run.exitCode !== 0) {
          throw new Error(run.stderr.trim().split("\n").at(-1) || "the sampler failed");
        }
        const answer = JSON.parse(run.stdout) as Decision | "native" | null;
        if (answer === "native") return;
        if (answer === null) {
          if (!previous) throw new Error("sampler held a draw that this session does not have");
          return { held: { ...previous, requests: previous.requests + 1 }, fresh: false };
        }
        return { held: { decision: answer, time: Date.now(), requests: 1 }, fresh: true };
      } catch (error) {
        if (turns.has(turnId) && !next.signal.aborted) {
          $.ui.status(`RDD unmanaged · ${error instanceof Error ? error.message : "sampler unavailable"}`);
          record(() => $.session.id(), (stdin) =>
            $.process.run([installation.program, "__record"], { timeoutMs: 3000, stdin }), "unmanaged");
        }
      }
    })();
    turns.set(turnId, draw);
    await draw;
    if (!next.signal.aborted && turns.get(turnId) === draw) {
      // A draw only becomes the reusable commitment when a step takes it.
      held = undefined;
    }
    return next(e);
  });

  on("turn.step", async function* ($, e, next) {
    const pending = e.agentId === undefined ? turns.get(e.turnId) : undefined;
    const turn = pending && await pending;
    if (!turn || turns.get(e.turnId) !== pending || next.signal.aborted) return yield* next(e);
    const { decision } = turn.held;
    const first = turn.baseline === undefined;
    if (first) {
      turn.baseline = { model: e.model, effort: e.effort };
      if (turn.fresh) turn.held.native = turn.baseline;
      held = turn.held;
    }
    const baseline = turn.baseline!;
    const original = turn.held.native;
    const overridden = !turn.fresh && original !== undefined
      && (baseline.model !== original.model || baseline.effort !== original.effort);
    // If the host changes the input model mid-turn, leave that path to it.
    const native = overridden || e.model !== baseline.model;
    if (first || (native && !turn.overridden)) {
      const state = native ? "overridden" : turn.fresh ? "requested" : "held";
      $.ui.status(native ? "RDD · native override"
        : `RDD · ${turn.fresh ? "" : "held · "}${decision.model}${decision.effort ? ` · ${decision.effort}` : ""}`);
      record(() => $.session.id(), (stdin) =>
        $.process.run([installation.program, "__record"], { timeoutMs: 3000, stdin }), state, decision);
    }
    turn.overridden ||= native;
    if (turn.overridden) return yield* next(e);
    return yield* next({
      ...e,
      model: decision.model,
      ...(decision.effort ? { effort: decision.effort } : {}),
    });
  });

  on("turn.complete", ($, e, next) => {
    if (e.agentId === undefined) {
      turns.delete(e.turnId);
      $.ui.status(undefined);
    }
    return next(e);
  });

  on("session.end", async ($, e, next) => {
    turns.clear();
    held = undefined;
    mode = "default";
    reset = false;
    $.ui.status(undefined);
    if (await $.env.get("RDD_CLAUDE_PAUSED_SESSION") === e.sessionId) {
      await $.env.set("RDD_CLAUDE_PAUSED_SESSION", undefined);
    }
    return next(e);
  });
};
