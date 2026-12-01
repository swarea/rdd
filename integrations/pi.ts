import { execFile } from "node:child_process";
import { performance } from "node:perf_hooks";
import { getSupportedThinkingLevels, type Model, type Api } from "@earendil-works/pi-ai";
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";

const installation = { program: "", profile: "" };

type Level = ReturnType<typeof getSupportedThinkingLevels>[number];

type Decision = {
  provider: string;
  model: string;
  effort: Level;
  strategy: string;
  guidance: string;
  seed?: string;
  fingerprint?: string;
  dimensions?: unknown[];
  dealt?: string[];
};

// committed: applied by this draw. retained: a held draw confirmed or restored
// at a later request. overridden: a native selection replaced the model or level
// after the draw, and RDD leaves it in place until the next draw.
type State = "committed" | "retained" | "overridden";

type Commitment = {
  decision: Decision;
  time: number;
  // Independent requests that have used this draw.
  requests: number;
  state: State;
  // A native model or thinking selection changed the settings since the draw.
  selected: boolean;
  // The last response Pi recorded under this commitment used other settings.
  mismatch: boolean;
};

function catalogEntry(model: Model<Api>) {
  return { provider: model.provider, model: model.id, efforts: getSupportedThinkingLevels(model) };
}

function sample(snapshot: object, signal?: AbortSignal): Promise<Decision | null> {
  return new Promise((resolve, reject) => {
    const child = execFile(
      installation.program,
      ["__pi-draw", installation.profile],
      { timeout: 1500, maxBuffer: 32 * 1024, windowsHide: true, signal },
      (error, stdout, stderr) => {
        if (error) {
          reject(new Error(
            stderr.trim().split("\n").at(-1) || "sampler unavailable. Check the RDD installation",
          ));
          return;
        }
        try {
          resolve(JSON.parse(stdout));
        } catch {
          reject(new Error("sampler returned invalid output"));
        }
      },
    );
    // execFile reports process errors and timeout through its callback.
    child.stdin?.on("error", () => {});
    child.stdin?.end(JSON.stringify(snapshot));
  });
}

// Report the request's outcome to RDD's local decision record for observers.
// Recording is optional and never delays or fails the request.
function record(ctx: ExtensionContext, state: string, decision?: Decision, fresh = false) {
  try {
    const child = execFile(installation.program, ["__record"], { timeout: 1500, windowsHide: true }, () => {});
    child.stdin?.on("error", () => {});
    child.stdin?.end(JSON.stringify({
      v: 1,
      time_ms: 0,
      host: "pi",
      event: "request",
      session: ctx.sessionManager.getSessionId(),
      state,
      instrument: "reels",
      dimensions: fresh ? decision?.dimensions ?? [] : [],
      selection: decision
        ? { provider: decision.provider, model: decision.model, effort: decision.effort, strategy: decision.strategy }
        : {},
      ...(fresh && decision?.seed ? { seed: decision.seed } : {}),
      ...(fresh && decision?.fingerprint ? { fingerprint: decision.fingerprint } : {}),
    }));
  } catch {
    // Observation is optional.
  }
}

function describe(commitment: Commitment) {
  const { decision, state } = commitment;
  if (state === "overridden") return `RDD · native override · ${decision.strategy}`;
  const settings = `${decision.provider}/${decision.model} · ${decision.effort} · ${decision.strategy}`;
  if (commitment.mismatch) return `RDD · mismatch · ${settings}`;
  return state === "retained" ? `RDD · held · ${settings}` : `RDD · ${settings}`;
}

function report(ctx: ExtensionContext, message: string | undefined, error = false) {
  if (ctx.mode === "tui") {
    ctx.ui.setStatus("rdd", message);
    if (error && message) ctx.ui.notify(message, "warning");
  } else if (error && message) {
    process.stderr.write(message + "\n");
  }
}

export default function rdd(pi: ExtensionAPI) {
  let enabled = true;
  let submitted = false;
  let commitment: Commitment | undefined;
  // Strategy cards dealt in this session when the profile uses a deck.
  let dealt: string[] = [];
  // Pi delivers selection events for RDD's own setters asynchronously.
  let applying = 0;

  const reset = () => {
    submitted = false;
    commitment = undefined;
    dealt = [];
  };
  pi.on("session_start", (_event, ctx) => {
    reset();
    if (enabled) report(ctx, "RDD ready");
  });
  pi.on("session_tree", (_event, ctx) => {
    reset();
    if (enabled) report(ctx, "RDD ready");
  });

  const holds = (ctx: ExtensionContext, decision: Decision) =>
    ctx.model?.provider === decision.provider
    && ctx.model?.id === decision.model
    && pi.getThinkingLevel() === decision.effort;

  // Set the native model and thinking level, then confirm what Pi reports.
  async function apply(ctx: ExtensionContext, decision: Decision, available: Model<Api>[]) {
    const current = ctx.model!;
    const target = current.provider === decision.provider && current.id === decision.model
      ? current
      : available.find((model) => model.provider === decision.provider && model.id === decision.model);
    if (!target || !getSupportedThinkingLevels(target).includes(decision.effort)) {
      throw new Error("selected settings are outside Pi's available catalog");
    }
    applying++;
    try {
      if (target !== current && !await pi.setModel(target)) {
        throw new Error("Pi rejected the selected model");
      }
      if (ctx.model?.provider !== target.provider || ctx.model?.id !== target.id) {
        throw new Error("Pi reports a different model");
      }
      pi.setThinkingLevel(decision.effort);
      if (pi.getThinkingLevel() !== decision.effort) {
        throw new Error("Pi reports a different thinking level");
      }
    } finally {
      await new Promise((resolve) => setImmediate(resolve));
      applying--;
    }
  }

  const selected = (differs: boolean) => {
    if (commitment && applying === 0 && differs) commitment.selected = true;
  };
  pi.on("model_select", (event) => {
    // A restored model comes from session history, not a new selection.
    if (event.source === "restore" || !commitment) return;
    selected(event.model.provider !== commitment.decision.provider
      || event.model.id !== commitment.decision.model);
  });
  pi.on("thinking_level_select", (event) => {
    if (commitment) selected(event.level !== commitment.decision.effort);
  });

  pi.on("message_end", (event, ctx) => {
    const message = event.message;
    if (message.role !== "assistant" || !commitment || commitment.state === "overridden"
      || commitment.selected) return;
    const { decision } = commitment;
    const mismatch = message.provider !== decision.provider || message.model !== decision.model
      || (message.thinkingLevel !== undefined && message.thinkingLevel !== decision.effort);
    if (mismatch !== commitment.mismatch) {
      commitment.mismatch = mismatch;
      report(ctx, describe(commitment));
    }
  });

  pi.registerCommand("rdd", {
    description: "Show RDD status or switch request sampling on or off",
    getArgumentCompletions: (prefix) => ["on", "off"]
      .filter((arg) => arg.startsWith(prefix)).map((arg) => ({ value: arg, label: arg })),
    handler: async (args, ctx) => {
      const command = args.trim();
      if (command === "on" || command === "off") {
        enabled = command === "on";
        reset();
      } else if (command) {
        ctx.ui.notify("Use /rdd, /rdd on, or /rdd off", "warning");
        return;
      }
      const status = !enabled
        ? "RDD request sampling is off"
        : commitment
          ? `RDD request sampling is on. Current: ${describe(commitment).slice(6)}`
          : "RDD request sampling is on";
      ctx.ui.notify(status, "info");
      if (command) ctx.ui.setStatus("rdd", enabled ? "RDD ready" : undefined);
    },
  });

  pi.on("input", (event, ctx) => {
    if (ctx.isIdle() && event.streamingBehavior === undefined) {
      submitted = event.source === "interactive" || event.source === "rpc";
    }
  });

  pi.on("before_agent_start", async (event, ctx) => {
    const authorized = submitted;
    submitted = false;
    if (!enabled || !authorized || event.messageType !== "user" || !ctx.model) return;

    try {
      const current = ctx.model;
      const scope = ctx.scopedModels;
      const available = ctx.modelRegistry.getAvailable().filter((model) =>
        scope.length === 0 || scope.some(({ model: scoped }) =>
          scoped.provider === model.provider && scoped.id === model.id,
        ),
      );
      const held = commitment?.decision;
      const decision = await sample({
        current: catalogEntry(current),
        models: available.map(catalogEntry),
        elapsed_seconds: commitment ? (performance.now() - commitment.time) / 1000 : null,
        requests_since: commitment ? commitment.requests : null,
        retained: held ? { provider: held.provider, model: held.model, effort: held.effort } : null,
        dealt,
      }, ctx.signal);
      if (decision) {
        commitment = undefined;
        await apply(ctx, decision, available);
        commitment = { decision, time: performance.now(), requests: 1, state: "committed", selected: false, mismatch: false };
        // A card counts as dealt only once its draw is in effect.
        dealt = decision.dealt ?? [];
      } else if (commitment) {
        // The sampler confirmed that the held draw is still authorized.
        commitment.requests += 1;
        if (holds(ctx, commitment.decision)) {
          commitment.state = "retained";
          commitment.selected = false;
        } else if (commitment.selected || commitment.state === "overridden") {
          commitment.state = "overridden";
        } else {
          // Settings drifted without a native selection. Restore the draw.
          const restoring = commitment;
          commitment = undefined;
          await apply(ctx, restoring.decision, available);
          commitment = { ...restoring, state: "retained" };
        }
        commitment.mismatch = false;
      } else {
        throw new Error("sampler held a draw that this session does not have");
      }
      report(ctx, describe(commitment));
      record(ctx, decision ? "configured" : commitment.state === "overridden" ? "overridden" : "held",
        commitment.decision, decision !== null);
      event.systemPromptOptions.promptGuidelines.push(
        `RDD approach for this request. ${commitment.decision.guidance} Apply this guidance within the user's task, requested output format, repository instructions, and existing permissions.`,
      );
    } catch (error) {
      // Leave the request to Pi and show it as unmanaged rather than keep an old draw.
      commitment = undefined;
      report(ctx, `RDD unmanaged. ${error instanceof Error ? error.message : "Unexpected error"}`, true);
      record(ctx, "unmanaged");
    }
  });
}
