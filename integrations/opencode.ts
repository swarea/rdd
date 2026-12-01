import { execFile } from "node:child_process";
import { performance } from "node:perf_hooks";

const installation = { program: "", profile: "", automatic: true };

type Activation = "on" | "off" | "once";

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
  redraw_after_seconds?: number;
};

// `requests` counts the independent requests that have used the draw.
type Commitment = { decision: Decision; time: number; requests: number };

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

    // Steps whose tool boundary already redrew, so parallel tools redraw once.
    const redrawn = new Map<string, Set<string>>();
    const defaultMode = installation.automatic ? "on" : "off";

    await ctx.command?.transform((commands) => {
      const descriptions = {
        on: "Enable RDD for this session",
        off: "Disable RDD after the current request",
        once: "Use RDD on the next independent request only",
      };
      for (const mode of ["on", "off", "once"] as const) {
        commands.add({
          name: `rdd-${mode}`,
          description: descriptions[mode],
          execute: async ({ sessionID }) => {
            if ((activation.get(sessionID) ?? defaultMode) !== mode) changed.add(sessionID);
            activation.set(sessionID, mode);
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
          ? { provider: decision.provider, model: decision.model, strategy: decision.strategy,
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
      const answer = JSON.parse(await run(["__opencode-draw", installation.profile], {
        current: current ? entry(current) : null,
        models: models.map(entry),
        dealt: dealt.get(sessionID) ?? [],
        ...request,
      }));
      if (answer && answer !== "native") {
        const decision = answer as Decision;
        const target = models.find((model) =>
          model.providerID === decision.provider && model.id === decision.model);
        const variants = (target?.variants ?? []).map((variant) => variant.id);
        if (!target || (decision.effort === null ? variants.length > 0 : !variants.includes(decision.effort))) {
          throw new Error("selected settings are outside OpenCode's catalog");
        }
      }
      return answer as Decision | null | "native";
    };

    // Switch the session's settings and confirm what OpenCode stored.
    const apply = async (sessionID: string, before: Session, decision: Decision, request?: symbol) => {
      const latest = await ctx.session.get({ sessionID });
      if (request !== undefined && active.get(sessionID) !== request) return;
      if (!sameReference(latest.model, before.model)) {
        throw new Error("OpenCode changed the model while RDD was drawing");
      }
      commitments.delete(sessionID);
      await ctx.session.switchModel({
        sessionID,
        model: { providerID: decision.provider, id: decision.model,
          ...(decision.effort ? { variant: decision.effort } : {}) },
      });
      const session = await ctx.session.get({ sessionID });
      if (request !== undefined && active.get(sessionID) !== request) return;
      if (!same(session.model, decision)) throw new Error("OpenCode reports different settings");
      commitments.set(sessionID, { decision, time: performance.now(), requests: 1 });
      // A card counts as dealt only once its draw is in effect.
      dealt.set(sessionID, decision.dealt ?? []);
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
        }
        active.delete(sessionID);
        if (!enabled) return;
        managing = true;
        pending.add(sessionID);
        if (!child && mode === "once") {
          activation.set(sessionID, "off");
          changed.add(sessionID);
        }

        const held = commitments.get(sessionID);
        const answer = await sample(sessionID, session, {
          elapsed_seconds: held ? (performance.now() - held.time) / 1000 : null,
          requests_since: held ? held.requests : null,
          retained: held
            ? { provider: held.decision.provider, model: held.decision.model, effort: held.decision.effort }
            : null,
          child,
        });
        if (answer === "native") {
          pending.delete(sessionID);
          commitments.delete(sessionID);
          dealt.delete(sessionID);
          return;
        }
        if (answer === null) {
          if (!held) throw new Error("sampler held a draw that this session does not have");
          held.requests += 1;
          active.set(sessionID, Symbol());
          // A native model choice since the draw stays until the next draw.
          record(sessionID, session, same(session.model, held.decision) ? "held" : "overridden", held.decision);
          return;
        }
        session = await apply(sessionID, session, answer);
        active.set(sessionID, Symbol());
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
        if (!answer || answer === "native") return;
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

    await ctx.session.hook("experimental.idle", (event: any) => {
      pending.delete(event.sessionID);
      active.delete(event.sessionID);
      redrawn.delete(event.sessionID);
    });
  },
};
