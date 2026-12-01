import { execFile } from "node:child_process";

const installation = { program: "", profile: "" };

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
type ModelInfo = { providerID: string; id: string; variants?: { id: string }[] };
type Context = {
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

export default {
  id: "rdd",
  setup: async (ctx: Context) => {
    const commitments = new Map<string, Commitment>();
    // A drawn session waits for its execution to start. Input that arrives
    // before then belongs to the same execution.
    const pending = new Set<string>();
    // Strategy cards dealt per session when the profile uses a deck.
    const dealt = new Map<string, string[]>();

    // Report to RDD's local decision record. Observation never blocks a request.
    // Steps whose tool boundary already redrew, so parallel tools redraw once.
    const redrawn = new Set<string>();

    const record = (sessionID: string, session: Session | undefined, state: string,
      decision?: Decision, fresh = false, interval = false) => {
      run(["__record"], {
        v: 1,
        time_ms: 0,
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
      const models = (await ctx.model.list()).data;
      const entry = (model: ModelInfo): Catalog => ({
        provider: model.providerID,
        model: model.id,
        efforts: (model.variants ?? []).map((variant) => variant.id),
      });
      const reference = session.model ?? (await ctx.model.default()).data;
      const current = models.find((model) =>
        model.providerID === reference.providerID && model.id === reference.id);
      if (!current) throw new Error("the current model is outside OpenCode's catalog");
      const answer = JSON.parse(await run(["__opencode-draw", installation.profile], {
        current: entry(current),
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
    const apply = async (sessionID: string, decision: Decision) => {
      commitments.delete(sessionID);
      await ctx.session.switchModel({
        sessionID,
        model: { providerID: decision.provider, id: decision.model,
          ...(decision.effort ? { variant: decision.effort } : {}) },
      });
      const session = await ctx.session.get({ sessionID });
      if (!same(session.model, decision)) throw new Error("OpenCode reports different settings");
      commitments.set(sessionID, { decision, time: Date.now(), requests: 1 });
      // A card counts as dealt only once its draw is in effect.
      dealt.set(sessionID, decision.dealt ?? []);
      return session;
    };

    await ctx.session.hook("prompt", async (event: any) => {
      const sessionID: string = event.sessionID;
      let session: Session | undefined;
      try {
        session = await ctx.session.get({ sessionID });
        const time = session.time ?? {};
        const busy = time.busy !== undefined && (time.idle === undefined || time.busy > time.idle);
        // Queued, steered, and automated input joins the current commitment.
        if (busy || pending.has(sessionID) || event.metadata?.automation || event.metadata?.source) return;
        const child = session.parentID !== undefined;
        // A subagent draws once, before its first run. Resumed children keep their settings.
        if (child && (commitments.has(sessionID) || time.busy !== undefined || time.idle !== undefined)) return;

        const held = commitments.get(sessionID);
        const answer = await sample(sessionID, session, {
          elapsed_seconds: held ? (Date.now() - held.time) / 1000 : null,
          requests_since: held ? held.requests : null,
          retained: held
            ? { provider: held.decision.provider, model: held.decision.model, effort: held.decision.effort }
            : null,
          child,
        });
        if (answer === "native") return;
        if (answer === null) {
          if (!held) throw new Error("sampler held a draw that this session does not have");
          held.requests += 1;
          // A native model choice since the draw stays until the next draw.
          record(sessionID, session, same(session.model, held.decision) ? "held" : "overridden", held.decision);
          return;
        }
        pending.add(sessionID);
        session = await apply(sessionID, answer as Decision);
        record(sessionID, session, "configured", answer as Decision, true);
      } catch {
        // Leave the request to OpenCode rather than keep an old draw.
        commitments.delete(sessionID);
        pending.delete(sessionID);
        record(sessionID, session, "unmanaged");
      }
    });

    await ctx.session.hook("context", (event: any) => {
      pending.delete(event.sessionID);
      const commitment = commitments.get(event.sessionID);
      if (!commitment || !Array.isArray(event.system)) return;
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
      const step = `${sessionID}:${event.messageID}`;
      const held = commitments.get(sessionID);
      const after = held?.decision.redraw_after_seconds;
      if (!held || !after || redrawn.has(step) || (Date.now() - held.time) / 1000 < after) return;
      redrawn.add(step);
      let session: Session | undefined;
      try {
        session = await ctx.session.get({ sessionID });
        // A model chosen during the run stays. The timer does not override it.
        if (!same(session.model, held.decision)) return;
        const answer = await sample(sessionID, session, {
          elapsed_seconds: null,
          retained: null,
          child: false,
        });
        if (!answer || answer === "native") return;
        session = await apply(sessionID, answer);
        record(sessionID, session, "configured", answer, true, true);
      } catch {
        // Keep the earlier draw only if the session still runs it. Once the
        // switch may have happened, the run is unmanaged, not the old draw.
        try {
          const now = await ctx.session.get({ sessionID });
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
    });
  },
};
