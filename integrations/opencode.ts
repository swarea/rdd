import { execFile } from "node:child_process";
import { readdirSync } from "node:fs";
import { dirname } from "node:path";
import { performance } from "node:perf_hooks";

const installation = { program: "", profile: "", automatic: true };

type Activation = "on" | "off" | "once" | "restore";

type ModelRef = { providerID: string; id: string; variant?: string };

type Decision = {
  provider: string;
  model: string;
  effort: string | null;
  strategy: string;
  guidance: string;
  seed?: string;
  fingerprint?: string;
  dimensions?: unknown[];
  dealt?: string[];
  /** Model capsules taken from a finite pool once this draw is in effect. */
  models_used?: string[];
  redraw_after_seconds?: number;
};

/** The sampler kept the model and may supply a new variant or strategy. */
type Kept = {
  held: true;
  /** A new variant for the held model, drawn for this request. */
  effort?: string | null;
  /** The held card with its current guidance, or a new card. */
  strategy?: string;
  guidance?: string;
  seed?: string;
  dimensions?: unknown[];
  dealt?: string[];
};

// `requests` counts the independent requests that have used the draw.
type Commitment = { decision: Decision; time: number; requests: number; effortAt: number; strategyAt: number };

type Catalog = { provider: string; model: string; efforts: string[] };

// Minimal shapes of the OpenCode 2 plugin API that this plugin uses.
type Session = {
  parentID?: string;
  model?: ModelRef;
  time?: { busy?: number; idle?: number };
};
type ModelInfo = { providerID: string; id: string; enabled?: boolean; variants?: { id: string }[] };
type Context = {
  command?: {
    transform(register: (editor: {
      add(command: { name: string; description: string; execute(input: { sessionID: string }): Promise<void> }): void;
    }) => void): Promise<unknown>;
  };
  model: {
    list(): Promise<{ data: ModelInfo[] }>;
    default(): Promise<{ data: ModelInfo }>;
  };
  session: {
    get(input: { sessionID: string }): Promise<Session>;
    switchModel(input: { sessionID: string; model: ModelRef }): Promise<unknown>;
    hook(name: string, callback: (event: any) => unknown): Promise<unknown>;
  };
  tool: {
    hook(name: string, callback: (event: any) => unknown): Promise<unknown>;
  };
};

function run(args: string[], input: object, timeout = 1500): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = execFile(
      installation.program,
      args,
      { timeout, maxBuffer: 32 * 1024, windowsHide: true },
      (error, stdout, stderr) => {
        if (error) {
          reject(new Error(String(stderr).trim().split("\n").at(-1) || "sampler unavailable"));
        } else {
          resolve(String(stdout));
        }
      },
    );
    child.stdin?.on("error", () => {});
    child.stdin?.end(JSON.stringify(input));
  });
}

/** Named profiles are `rdd.<name>.json` beside the default `rdd.json`. */
function profileNames() {
  try {
    return readdirSync(dirname(installation.profile))
      .map((file) => /^rdd\.([a-z0-9][a-z0-9_-]{0,31})\.json$/.exec(file)?.[1])
      .filter((name): name is string => name !== undefined)
      .sort();
  } catch {
    return [];
  }
}

const same = (left: ModelRef | undefined, decision: Decision) =>
  left?.providerID === decision.provider && left?.id === decision.model
  && (left?.variant ?? null) === decision.effort;

const sameReference = (left?: ModelRef, right?: ModelRef) =>
  left?.providerID === right?.providerID && left?.id === right?.id
  && left?.variant === right?.variant;

export default {
  id: "rdd",
  setup: async (ctx: Context) => {
    const commitments = new Map<string, Commitment>();
    const activation = new Map<string, Activation>();
    const changed = new Set<string>();
    const active = new Map<string, symbol>();
    // A drawn session waits for its execution to start. Input that arrives
    // before then belongs to the same execution.
    const pending = new Set<string>();
    const admitting = new Map<string, Promise<void>>();
    // Strategy cards dealt per session when the profile uses a deck.
    const dealt = new Map<string, string[]>();
    // Model capsules taken per session when the profile deals models.
    const modelsUsed = new Map<string, string[]>();
    // Profiles chosen per session. Others use the one OpenCode was launched
    // with through RDD_PROFILE, or the default. Subagents follow their parent.
    const profiles = new Map<string, string>();
    const launched = process.env.RDD_PROFILE || undefined;
    const profileFor = (sessionID: string, session: Session) =>
      profiles.get(sessionID) ?? (session.parentID ? profiles.get(session.parentID) : undefined) ?? launched;

    // Settings before a one-request draw, restored when the session idles.
    const restoring = new Map<string, ModelRef>();

    // Steps whose tool boundary already redrew, so parallel tools redraw once.
    const redrawn = new Map<string, Set<string>>();
    const defaultMode = installation.automatic ? "on" : "off";

    await ctx.command?.transform((commands) => {
      const descriptions = {
        on: "Enable RDD for this session",
        off: "Disable RDD after the current request",
        once: "Use RDD on the next independent request only",
        restore: "Use RDD on the next request, then restore the earlier settings",
      };
      for (const mode of ["on", "off", "once", "restore"] as const) {
        commands.add({
          name: `rdd-${mode}`,
          description: descriptions[mode],
          execute: async ({ sessionID }) => {
            if ((activation.get(sessionID) ?? defaultMode) !== mode) changed.add(sessionID);
            activation.set(sessionID, mode);
          },
        });
      }
      // OpenCode commands take no arguments, so each profile found at
      // startup has its own command.
      for (const name of ["default", ...profileNames().filter((name) => name !== "default")]) {
        commands.add({
          name: `rdd-profile-${name}`,
          description: `Use RDD profile ${name} in this session from its next request`,
          execute: async ({ sessionID }) => {
            const before = profiles.get(sessionID) ?? launched ?? "default";
            profiles.set(sessionID, name);
            // The next request draws under the new profile.
            if (before !== name) changed.add(sessionID);
          },
        });
      }
    });

    const record = (sessionID: string, session: Session | undefined, state: string,
      decision?: Decision, fresh = false, interval = false) => {
      run(["__record"], {
        v: 1,
        time_ms: Date.now(),
        host: "opencode",
        event: interval ? "interval" : session?.parentID ? "delegation" : "request",
        session: sessionID,
        ...(session?.parentID ? { parent: session.parentID } : {}),
        state,
        instrument: "reels",
        dimensions: fresh ? decision?.dimensions ?? [] : [],
        selection: decision
          ? { provider: decision.provider, model: decision.model,
            // Restored native settings carry no RDD guidance.
            ...(state === "native" ? {} : { strategy: decision.strategy }),
            ...(decision.effort ? { effort: decision.effort } : {}) }
          : {},
        ...(fresh && decision?.seed ? { seed: decision.seed } : {}),
        ...(fresh && decision?.fingerprint ? { fingerprint: decision.fingerprint } : {}),
      }).catch(() => {});
    };

    // Ask the sampler for this session. Returns a decision, null to hold, or "native".
    const sample = async (sessionID: string, session: Session, request: object) => {
      const models = (await ctx.model.list()).data.filter((model) => model.enabled !== false);
      const entry = (model: ModelInfo): Catalog => ({
        provider: model.providerID,
        model: model.id,
        efforts: (model.variants ?? []).map((variant) => variant.id),
      });
      const reference = session.model ?? (await ctx.model.default()).data;
      const current = models.find((model) =>
        model.providerID === reference.providerID && model.id === reference.id);
      const profile = profileFor(sessionID, session);
      // A subagent keeps the profile it started with, and passes it on.
      if (session.parentID && profile) profiles.set(sessionID, profile);
      const answer = JSON.parse(await run(["__opencode-draw", installation.profile,
        ...(profile ? ["--profile", profile] : [])], {
        current: current ? entry(current) : null,
        models: models.map(entry),
        dealt: dealt.get(sessionID) ?? [],
        models_used: modelsUsed.get(sessionID) ?? [],
        ...request,
      }));
      if (answer && answer !== "native" && !("held" in answer)) {
        const decision = answer as Decision;
        const target = models.find((model) =>
          model.providerID === decision.provider && model.id === decision.model);
        const variants = (target?.variants ?? []).map((variant) => variant.id);
        if (!target || (decision.effort === null ? variants.length > 0 : !variants.includes(decision.effort))) {
          throw new Error("selected settings are outside OpenCode's catalog");
        }
      }
      return answer as Decision | Kept | null | "native";
    };

    // Switch the session's settings and confirm what OpenCode stored.
    const apply = async (sessionID: string, before: Session, decision: Decision, request?: symbol) => {
      const latest = await ctx.session.get({ sessionID });
      if (request !== undefined && active.get(sessionID) !== request) return;
      if (!sameReference(latest.model, before.model)) {
        throw new Error("OpenCode changed the model while RDD was drawing");
      }
      commitments.delete(sessionID);
      let session = latest;
      if (!same(latest.model, decision)) {
        await ctx.session.switchModel({
          sessionID,
          model: { providerID: decision.provider, id: decision.model,
            ...(decision.effort ? { variant: decision.effort } : {}) },
        });
        session = await ctx.session.get({ sessionID });
      }
      if (request !== undefined && active.get(sessionID) !== request) return;
      if (!same(session.model, decision)) throw new Error("OpenCode reports different settings");
      commitments.set(sessionID, { decision, time: performance.now(), requests: 1, effortAt: 1, strategyAt: 1 });
      // A card counts as dealt, and a model capsule as taken, only once
      // OpenCode confirms the drawn settings.
      dealt.set(sessionID, decision.dealt ?? []);
      modelsUsed.set(sessionID, decision.models_used ?? []);
      return session;
    };

    await ctx.session.hook("prompt", async (event: any) => {
      const sessionID: string = event.sessionID;
      if (event.metadata?.automation || event.metadata?.source) return;
      const underway = admitting.get(sessionID);
      if (underway) return underway;
      // The native prompt hook runs before admission. Concurrent deliveries
      // must wait for the first selection instead of entering with old settings.
      const task = admit(sessionID);
      admitting.set(sessionID, task);
      try {
        await task;
      } finally {
        admitting.delete(sessionID);
      }
    });

    async function admit(sessionID: string) {
      let session: Session | undefined;
      let managing = false;
      try {
        // A manual install also covers children of an active parent.
        if ((activation.get(sessionID) ?? defaultMode) === "off" && active.size === 0) {
          commitments.delete(sessionID);
          dealt.delete(sessionID);
          modelsUsed.delete(sessionID);
          return;
        }
        session = await ctx.session.get({ sessionID });
        const time = session.time ?? {};
        const busy = time.busy !== undefined && (time.idle === undefined || time.busy > time.idle);
        // Queued, steered, and automated input joins the current commitment.
        if (busy || pending.has(sessionID)) return;
        const child = session.parentID !== undefined;
        // A subagent draws once, before its first run. Resumed children keep their settings.
        if (child && (commitments.has(sessionID) || time.busy !== undefined || time.idle !== undefined)) return;
        const mode = activation.get(sessionID) ?? defaultMode;
        const enabled = session.parentID !== undefined
          ? active.has(session.parentID) : mode !== "off";
        if (changed.delete(sessionID) || !enabled) {
          commitments.delete(sessionID);
          dealt.delete(sessionID);
          modelsUsed.delete(sessionID);
        }
        active.delete(sessionID);
        if (!enabled) return;
        managing = true;
        pending.add(sessionID);
        if (!child && (mode === "once" || mode === "restore")) {
          activation.set(sessionID, "off");
          changed.add(sessionID);
        }
        // The settings to return to after a one-request draw.
        const fallback = !child && mode === "restore"
          ? session.model ?? (await ctx.model.default()).data : undefined;
        const earlier: ModelRef | undefined = fallback && {
          providerID: fallback.providerID, id: fallback.id,
          ...(session.model?.variant ? { variant: session.model.variant } : {}),
        };

        const held = commitments.get(sessionID);
        const answer = await sample(sessionID, session, {
          elapsed_seconds: held ? (performance.now() - held.time) / 1000 : null,
          requests_since: held ? held.requests : null,
          effort_requests_since: held ? held.requests - held.effortAt + 1 : null,
          strategy_requests_since: held ? held.requests - held.strategyAt + 1 : null,
          retained: held
            ? {
              provider: held.decision.provider, model: held.decision.model,
              effort: held.decision.effort, strategy: held.decision.strategy,
            }
            : null,
          child,
        });
        if (answer === "native") {
          pending.delete(sessionID);
          commitments.delete(sessionID);
          dealt.delete(sessionID);
          modelsUsed.delete(sessionID);
          return;
        }
        if (answer === null || "held" in answer) {
          if (!held) throw new Error("sampler held a draw that this session does not have");
          held.requests += 1;
          const native = !same(session.model, held.decision);
          // The model stays, with either held or newly drawn variant and strategy.
          const card = answer?.dimensions !== undefined && !native;
          if (answer) {
            // A native choice since the draw keeps its variant.
            const effort = native ? undefined : answer.effort;
            if (effort !== undefined && effort !== held.decision.effort) {
              const next = { ...held.decision, effort };
              await ctx.session.switchModel({
                sessionID,
                model: { providerID: next.provider, id: next.model, ...(effort ? { variant: effort } : {}) },
              });
              session = await ctx.session.get({ sessionID });
              if (!same(session.model, next)) throw new Error("OpenCode reports different settings");
            }
            held.decision = {
              ...held.decision,
              ...(effort !== undefined ? { effort } : {}),
              ...(answer.strategy !== undefined && answer.guidance !== undefined
                ? { strategy: answer.strategy, guidance: answer.guidance } : {}),
            };
            if (effort !== undefined) held.effortAt = held.requests;
            // A card sent with the request is played, override or not.
            if (answer.dealt) dealt.set(sessionID, answer.dealt);
            if (answer.seed !== undefined) held.strategyAt = held.requests;
          }
          active.set(sessionID, Symbol());
          if (card) {
            // A renewal gate alone kept the draw; nothing new was configured.
            const gateOnly = answer!.dimensions!.every((dimension) => (dimension as { name?: string }).name === "renewal");
            record(sessionID, session, gateOnly ? "held" : "configured",
              { ...held.decision, dimensions: answer!.dimensions, seed: answer!.seed }, true);
          } else {
            // A native model choice since the draw stays until the next draw.
            record(sessionID, session, native ? "overridden" : "held", held.decision);
          }
          return;
        }
        session = await apply(sessionID, session, answer);
        active.set(sessionID, Symbol());
        if (earlier) restoring.set(sessionID, earlier);
        record(sessionID, session, "configured", answer as Decision, true);
      } catch {
        // Leave the request to OpenCode rather than keep an old draw.
        commitments.delete(sessionID);
        pending.delete(sessionID);
        if (managing) record(sessionID, session, "unmanaged");
      }
    }

    await ctx.session.hook("context", (event: any) => {
      pending.delete(event.sessionID);
      const commitment = commitments.get(event.sessionID);
      if (!active.has(event.sessionID) || !commitment || !Array.isArray(event.system)) return;
      event.system.push({
        type: "text",
        text: `RDD approach for this request. ${commitment.decision.guidance} Apply this guidance within the user's task, requested output format, repository instructions, and existing permissions.`,
      });
    });

    // An opt-in timed redraw. After a tool finishes, the next model step of
    // the same run reads the session's settings again, so a draw applied
    // here takes effect without interrupting any running work. Retries run no
    // tools and keep their settings.
    await ctx.tool.hook("execute.after", async (event: any) => {
      const sessionID: string = event.sessionID;
      const step: string = event.messageID;
      const request = active.get(sessionID);
      const held = commitments.get(sessionID);
      const after = held?.decision.redraw_after_seconds;
      const elapsed = held ? (performance.now() - held.time) / 1000 : 0;
      if (!request || !held || !after
        || redrawn.get(sessionID)?.has(step) || elapsed < after) return;
      const seen = redrawn.get(sessionID) ?? new Set<string>();
      seen.add(step);
      redrawn.set(sessionID, seen);
      let session: Session | undefined;
      try {
        session = await ctx.session.get({ sessionID });
        if (session.parentID !== undefined) return;
        // A model chosen during the run stays. The timer does not override it.
        if (!same(session.model, held.decision)) return;
        const answer = await sample(sessionID, session, {
          elapsed_seconds: elapsed,
          retained: null,
          child: false,
          interval: true,
        });
        // A timed redraw retains nothing, so the sampler never keeps a draw here.
        if (!answer || answer === "native" || "held" in answer) return;
        session = await apply(sessionID, session, answer, request);
        if (session && active.get(sessionID) === request) {
          record(sessionID, session, "configured", answer, true, true);
        }
      } catch {
        if (active.get(sessionID) !== request) return;
        // Keep the earlier draw only if the session still runs it. Once the
        // switch may have happened, the run is unmanaged, not the old draw.
        try {
          const now = await ctx.session.get({ sessionID });
          if (active.get(sessionID) !== request) return;
          if (same(now.model, held.decision)) {
            commitments.set(sessionID, held);
            return;
          }
        } catch {
          // Fall through: the session's settings are unknown.
        }
        commitments.delete(sessionID);
        record(sessionID, session, "unmanaged", undefined, false, true);
      }
    });

    await ctx.session.hook("experimental.idle", async (event: any) => {
      const sessionID: string = event.sessionID;
      pending.delete(sessionID);
      active.delete(sessionID);
      redrawn.delete(sessionID);
      const earlier = restoring.get(sessionID);
      const held = commitments.get(sessionID);
      restoring.delete(sessionID);
      if (!earlier || !held) return;
      let session: Session | undefined;
      try {
        session = await ctx.session.get({ sessionID });
        // A model chosen during the request stays; restoring would undo it.
        if (!same(session.model, held.decision)) {
          record(sessionID, session, "overridden", held.decision);
          return;
        }
        const models = (await ctx.model.list()).data.filter((model) => model.enabled !== false);
        const target = models.find((model) =>
          model.providerID === earlier.providerID && model.id === earlier.id);
        const variants = (target?.variants ?? []).map((variant) => variant.id);
        // Settings OpenCode no longer offers stay as drawn.
        if (!target || (earlier.variant !== undefined && !variants.includes(earlier.variant))) return;
        await ctx.session.switchModel({ sessionID, model: earlier });
        session = await ctx.session.get({ sessionID });
        if (!sameReference(session.model, earlier)) throw new Error("OpenCode reports different settings");
        commitments.delete(sessionID);
        record(sessionID, session, "native", {
          ...held.decision, provider: earlier.providerID, model: earlier.id, effort: earlier.variant ?? null,
        });
      } catch {
        commitments.delete(sessionID);
        record(sessionID, session, "unmanaged");
      }
    });
  },
};
