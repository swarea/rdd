import type { Hook, Register } from "claude-code";

const installation = { program: "", profile: "" };

type Decision = {
  model: string;
  effort: "low" | "medium" | "high" | "xhigh" | "max" | null;
  seed?: string;
  dimensions?: unknown[];
  strategy?: { name: string; guidance: string };
  /** The deck's dealt cards once this decision's card is played. */
  dealt?: string[];
  /** Model capsules taken from a finite pool once a request uses this model. */
  models_used?: string[];
};

type Settings = { model: string; effort?: string | number };
type Held = { decision: Decision; time: number; requests: number; effortAt: number; strategyAt: number; native?: Settings };
/** The sampler kept the model and may supply a new effort or strategy. */
type Kept = {
  held: true;
  /** A new effort for the held model, drawn for this request. */
  effort?: Decision["effort"];
  strategy?: Decision["strategy"];
  dimensions?: unknown[];
  dealt?: string[];
  seed?: string;
};
type Turn = {
  held: Held;
  /** The walk origin and cadence to retain if a new effort is overridden. */
  priorEffort?: { effort: Decision["effort"]; at: number };
  fresh: boolean;
  /** A card was dealt for this request although the model is held. */
  card?: boolean;
  /** The deck once this request's card is played. */
  dealt?: string[];
  baseline?: Settings;
  overridden?: boolean;
  guided?: boolean;
};
/** A submission's draw; `entering` while its prompt.submit chain admits it. */
type Pending = { text: string; draw: Promise<Turn | undefined>; entering?: boolean };
type Context = Parameters<Hook<"turn.start">>[0];
type Activation = "default" | "on" | "off" | "once";

/** A named profile, `rdd.<name>.json` beside the default one. */
const profileName = /^[a-z0-9][a-z0-9_-]{0,31}$/;
function namedProfile(name: string | undefined) {
  if (name === undefined || name === "default") return installation.profile;
  const cut = Math.max(installation.profile.lastIndexOf("/"), installation.profile.lastIndexOf("\\"));
  return `${installation.profile.slice(0, cut + 1)}rdd.${name}.json`;
}

/**
 * The profile this conversation uses: one chosen with /rdd profile, tagged
 * with its session so other conversations of the process keep theirs, else
 * one the process was launched with through RDD_PROFILE. The hooks resolve
 * the same two variables.
 */
async function selectedProfile($: Pick<Context, "env" | "session">) {
  const chosen = await $.env.get("RDD_CLAUDE_PROFILE");
  if (chosen) {
    const cut = chosen.lastIndexOf("=");
    if (cut > 0 && chosen.slice(0, cut) === await $.session.id()) return chosen.slice(cut + 1);
  }
  const launched = await $.env.get("RDD_PROFILE");
  return launched || undefined;
}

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
  state: string, decision?: Decision, guided = false) {
  const time = Date.now();
  // Strategy is reported only for a request that carried its guidance.
  const strategy = guided ? decision?.strategy?.name : undefined;
  const dimensions = (decision?.dimensions ?? []).filter((dimension) => {
    const name = (dimension as { name?: string }).name;
    return strategy !== undefined || (name !== "strategy" && name !== "deck" && name !== "pool");
  });
  void sessionId().then((session) => write(JSON.stringify({
      v: 1, time_ms: time, host: "claude", event: "request", session, state,
      instrument: "reels",
      // A held record carries only the renewal gate that kept it.
      dimensions: state === "requested" || state === "held" ? dimensions : [],
      selection: decision ? {
        model: decision.model,
        ...(decision.effort ? { effort: decision.effort } : {}),
        ...(strategy !== undefined ? { strategy } : {}),
      } : {},
      ...(state === "requested" && decision?.seed ? { seed: decision.seed } : {}),
  }))).catch(() => undefined);
}

function guidance(decision: Decision) {
  // An interrupted prompt keeps its guidance in the transcript, so the
  // current card states that it replaces earlier ones.
  return decision.strategy ? `RDD approach for this request. ${decision.strategy.guidance} Apply this guidance within the user's task, requested output format, repository instructions, and existing permissions. If several RDD approaches appear, follow only the last one.` : undefined;
}

type State = {
  mode: Activation; held: Held | undefined; reset: boolean; firstRequest: boolean; dealt: string[];
  modelsUsed: string[];
};

function decide(s: State, $: Context, strategy: boolean, alive: () => boolean) {
  if (s.reset) {
    s.held = undefined;
    s.dealt = [];
    s.modelsUsed = [];
    s.reset = false;
  }
  const activation = s.mode;
  const previous = s.held;
  const initial = s.firstRequest;
  s.firstRequest = false;
  return (async (): Promise<Turn | undefined> => {
    try {
      if (initial && await $.env.get("RDD_CLAUDE_INITIAL_DRAW") === "1") {
        await $.env.set("RDD_CLAUDE_INITIAL_DRAW", undefined);
        return;
      }
      if (activation === "off") return;
      const paused = await $.env.get("RDD_CLAUDE_PAUSED_SESSION");
      if (paused && paused === await $.session.id()) return;
      if (activation === "once") {
        s.mode = "off";
        s.reset = true;
      }
      // The profile can change at an independent request boundary.
      const name = await selectedProfile($);
      const path = namedProfile(name);
      if (activation === "default" && await profileMode(async () =>
        await $.fs.exists(path) ? $.fs.read(path, { length: 65537 })
          // A chosen profile that is gone is reported by the sampler.
          : name && name !== "default" ? "{\"requests\":\"sample\"}" : undefined
      ) === "native") return;
      const maximum = await $.settings.read({ key: "maxEffortLevel" });
      const run = await $.process.run(
        [installation.program, "__claude-draw", installation.profile, "--session-policy",
          ...(name ? ["--profile", name] : [])],
        {
          timeoutMs: 1500,
          stdin: JSON.stringify({
            force: activation !== "default",
            max_effort: typeof maximum === "string" ? maximum : undefined,
            requests_since: previous?.requests,
            effort_requests_since: previous ? previous.requests - previous.effortAt + 1 : undefined,
            strategy_requests_since: previous ? previous.requests - previous.strategyAt + 1 : undefined,
            elapsed_seconds: previous ? Math.max(0, Date.now() - previous.time) / 1000 : undefined,
            retained: previous ? {
              model: previous.decision.model, effort: previous.decision.effort,
              strategy: previous.decision.strategy?.name,
            } : undefined,
            strategy,
            dealt: s.dealt,
            models_used: s.modelsUsed,
          }),
        },
      );
      if (!alive()) return;
      if (run.exitCode !== 0) {
        throw new Error(run.stderr.trim().split("\n").at(-1) || "the sampler failed");
      }
      const answer = JSON.parse(run.stdout) as Decision | Kept | "native" | null;
      if (answer === "native") return;
      if (answer === null || "held" in answer) {
        if (!previous) throw new Error("sampler held a draw that this session does not have");
        const card = answer?.dimensions !== undefined;
        const newEffort = answer?.effort !== undefined;
        const decision: Decision = answer === null ? previous.decision : {
          ...previous.decision,
          ...("effort" in answer ? { effort: answer.effort ?? null } : {}),
          // A held answer without a card leaves the held card in place.
          strategy: answer.strategy ?? previous.decision.strategy,
          ...(card ? { dimensions: answer.dimensions, seed: answer.seed } : {}),
        };
        return {
          held: {
            ...previous, decision, requests: previous.requests + 1,
            effortAt: newEffort ? previous.requests + 1 : previous.effortAt,
            strategyAt: answer?.seed !== undefined ? previous.requests + 1 : previous.strategyAt,
          },
          fresh: false, card, dealt: answer?.dealt,
          ...(newEffort ? { priorEffort: { effort: previous.decision.effort, at: previous.effortAt } } : {}),
        };
      }
      return { held: { decision: answer, time: Date.now(), requests: 1, effortAt: 1, strategyAt: 1 }, fresh: true, dealt: answer.dealt };
    } catch (error) {
      if (alive()) {
        $.ui.status(`RDD unmanaged · ${error instanceof Error ? error.message : "sampler unavailable"}`);
        record(() => $.session.id(), (stdin) =>
          $.process.run([installation.program, "__record"], { timeoutMs: 3000, stdin }), "unmanaged");
      }
    }
  })();
}

export const register: Register = (on) => {
  const s: State = { mode: "default", held: undefined, reset: false, firstRequest: true, dealt: [], modelsUsed: [] };
  const turns = new Map<string, Promise<Turn | undefined>>();


  on("session.start", async ($, e, next) => {
    if (e.isInteractive) {
      await $.command.register({
        name: "rdd",
        description: "Show or change Claude Code request sampling for this session",
        argumentHint: "on | off | once | pause | default | profile [NAME|default]",
      });
    }
    return next(e);
  });

  on("command.run", { command: "rdd" }, async ($, e, next) => {
    if (e.origin.kind !== "composer" && e.origin.kind !== "bridge") return next(e);
    const action = e.args.trim();
    const session = await $.session.id();
    const [word, name, extra] = action.split(/\s+/);
    if (word === "profile") {
      if (extra !== undefined || (name !== undefined && name !== "default" && !profileName.test(name))) {
        return { text: "Use /rdd profile NAME, where rdd.NAME.json sits beside rdd.json, or /rdd profile default." };
      }
      if (name !== undefined) {
        if (name !== "default" && !await $.fs.exists(namedProfile(name))) {
          return { text: `No profile ${namedProfile(name)}. Create it with rdd configure claude --profile ${name}.` };
        }
        const before = await selectedProfile($);
        // Choosing the launch profile, or the default without one, clears the choice.
        const launched = await $.env.get("RDD_PROFILE") || undefined;
        await $.env.set("RDD_CLAUDE_PROFILE", name === (launched ?? "default") ? undefined : `${session}=${name}`);
        if ((before ?? "default") !== name) s.reset = true;
      }
      const current = await selectedProfile($) ?? "default";
      return { text: `RDD uses profile ${current} (${namedProfile(current)}) in this conversation from its next request. rdd configure claude --list shows the others.` };
    }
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
      s.reset = true;
    }
    if (action === "on" || action === "off" || action === "once" || action === "default") {
      if (s.mode !== action) {
        s.mode = action;
        s.reset = true;
      }
    } else if (action) {
      return { text: "Use /rdd [on|off|once|pause|default], or /rdd profile [NAME|default]." };
    }
    const chosen = await selectedProfile($);
    const path = namedProfile(chosen);
    const profile = s.mode === "default" ? await profileMode(async () =>
      await $.fs.exists(path) ? $.fs.read(path, { length: 65537 }) : chosen ? "" : undefined
    ).catch(() => "invalid") : undefined;
    const summary = profile === "invalid" ? "has an unreadable or invalid profile"
      : profile === "sample" ? "is on by profile default"
      : profile === "native" ? "is off by profile default"
      : s.mode === "once" ? "is armed for one request" : `is ${s.mode}`;
    return { text: `RDD installed. Request sampling ${summary}${chosen && chosen !== "default" ? ` with profile ${chosen}` : ""}.` };
  });

  // Draws made when an idle conversation accepted a prompt, for the turn that
  // prompt starts. The text identifies it, unless another hook rewrote it.
  let pending: Pending[] = [];
  const waiting = (draw: Promise<Turn | undefined>) => pending.some((entry) => entry.draw === draw);

  // A prompt that starts a new main-loop turn draws here, so the strategy can
  // travel beside it as context the user does not see. Subagents receive
  // their prompts through agent.spawn and never pass this hook, and a prompt
  // delivered into a running turn belongs to that turn's request.
  on("prompt.submit", async ($, e, next) => {
    // Guidance follows the person's own prompts. Notifications, triggers, and
    // peer messages that start a turn draw model and effort at turn.start.
    const own = e.origin.kind === "composer" || e.origin.kind === "bridge" || e.origin.kind === "sdk";
    if (!own || e.command || e.isMeta || e.turnId !== undefined || e.text === "") return next(e);
    // A prompt cancelled while RDD draws ends quietly; nothing ran unmanaged.
    const draw: Promise<Turn | undefined> = decide(s, $, true, () => waiting(draw) && !next.signal.aborted);
    if (pending.length >= 8) pending = [];
    pending.push({ text: e.text, draw });
    const turn = await draw;
    const advice = turn && guidance(turn.held.decision);
    const attach = advice !== undefined && waiting(draw);
    const entry = pending.find((item) => item.draw === draw);
    // The turn this prompt starts begins before next() resolves, so while it
    // runs, this entry is the one entering.
    if (entry) entry.entering = true;
    const entered = await next(attach ? { ...e, context: [...(e.context ?? []), advice] } : e)
      .finally(() => {
        if (entry) entry.entering = false;
      });
    if (entered.drop !== undefined) {
      pending = pending.filter((entry) => entry.draw !== draw);
    } else if (turn && attach) {
      turn.guided = true;
    }
    return entered;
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
    // A turn whose prompt was not seen at submission draws without guidance.
    const entering = pending.filter((entry) => entry.entering);
    const matched = (entering.length === 1 ? entering[0] : undefined)
      ?? pending.find((entry) => entry.text === e.text)
      ?? (pending.length === 1 ? pending[0] : undefined);
    pending = [];
    const draw = matched?.draw ?? decide(s, $, false, () => turns.has(turnId) && !next.signal.aborted);
    turns.set(turnId, draw);
    await draw;
    if (!next.signal.aborted && turns.get(turnId) === draw) {
      // A draw only becomes the reusable commitment when a step takes it.
      s.held = undefined;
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
      // A card is played once its guidance reaches a model request.
      if (turn.guided && turn.dealt) s.dealt = turn.dealt;
    }
    const baseline = turn.baseline!;
    const original = turn.held.native;
    const overridden = !turn.fresh && original !== undefined
      && (baseline.model !== original.model || baseline.effort !== original.effort);
    // If the host changes the input model mid-turn, leave that path to it.
    const native = overridden || e.model !== baseline.model;
    if (first) {
      const prior = turn.priorEffort;
      if (native && prior) {
        // An unapplied effort cannot become the next walk's starting point.
        turn.held.effortAt = prior.at;
        turn.held.decision = { ...decision, effort: prior.effort };
      }
      s.held = turn.held;
    }
    if (first || (native && !turn.overridden)) {
      // A renewal gate alone kept the draw; nothing new was requested.
      const gateOnly = !turn.fresh && turn.card === true && (decision.dimensions ?? [])
        .every((dimension) => (dimension as { name?: string }).name === "renewal");
      const state = native ? "overridden"
        : turn.fresh || (turn.card && !gateOnly) ? "requested" : "held";
      const shown = native ? {
        ...decision,
        model: e.model,
        effort: typeof e.effort === "string" ? e.effort as Decision["effort"] : null,
      } : state === "held" && !gateOnly ? { ...decision, dimensions: undefined } : decision;
      $.ui.status(native ? "RDD · native override"
        : `RDD · ${turn.fresh ? "" : "held · "}${decision.model}${decision.effort ? ` · ${decision.effort}` : ""}`);
      record(() => $.session.id(), (stdin) =>
        $.process.run([installation.program, "__record"], { timeoutMs: 3000, stdin }), state, shown,
        // Guidance already sent stays with the request after a native override.
        turn.guided === true);
    }
    // A model capsule is taken once a model request uses the drawn model.
    if (first && turn.fresh && !native) s.modelsUsed = decision.models_used ?? [];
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
    pending = [];
    s.dealt = [];
    s.modelsUsed = [];
    s.held = undefined;
    s.mode = "default";
    s.reset = false;
    $.ui.status(undefined);
    if (await $.env.get("RDD_CLAUDE_PAUSED_SESSION") === e.sessionId) {
      await $.env.set("RDD_CLAUDE_PAUSED_SESSION", undefined);
    }
    return next(e);
  });
};
