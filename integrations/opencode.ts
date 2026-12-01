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
};

type Commitment = { decision: Decision; time: number };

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
    const record = (sessionID: string, session: Session | undefined, state: string,
      decision?: Decision, fresh = false) => {
      run(["__record"], {
        v: 1,
        time_ms: 0,
        host: "opencode",
        event: session?.parentID ? "delegation" : "request",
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
        const held = commitments.get(sessionID);
        const answer = JSON.parse(await run(["__opencode-draw", installation.profile], {
          current: entry(current),
          models: models.map(entry),
          elapsed_seconds: held ? (Date.now() - held.time) / 1000 : null,
          retained: held
            ? { provider: held.decision.provider, model: held.decision.model, effort: held.decision.effort }
            : null,
          child,
          dealt: dealt.get(sessionID) ?? [],
        }));
        if (answer === "native") return;
        if (answer === null) {
          if (!held) throw new Error("sampler held a draw that this session does not have");
          // A native model choice since the draw stays until the next draw.
          record(sessionID, session, same(session.model, held.decision) ? "held" : "overridden", held.decision);
          return;
        }
        const decision = answer as Decision;
        const target = models.find((model) =>
          model.providerID === decision.provider && model.id === decision.model);
        const variants = (target?.variants ?? []).map((variant) => variant.id);
        if (!target || (decision.effort === null ? variants.length > 0 : !variants.includes(decision.effort))) {
          throw new Error("selected settings are outside OpenCode's catalog");
        }
        commitments.delete(sessionID);
        dealt.set(sessionID, decision.dealt ?? []);
        pending.add(sessionID);
        await ctx.session.switchModel({
          sessionID,
          model: { providerID: decision.provider, id: decision.model,
            ...(decision.effort ? { variant: decision.effort } : {}) },
        });
        session = await ctx.session.get({ sessionID });
        if (!same(session.model, decision)) throw new Error("OpenCode reports different settings");
        commitments.set(sessionID, { decision, time: Date.now() });
        record(sessionID, session, "configured", decision, true);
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

    await ctx.session.hook("experimental.idle", (event: any) => {
      pending.delete(event.sessionID);
    });
  },
};
