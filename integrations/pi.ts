import { execFile } from "node:child_process";
import { existsSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { performance } from "node:perf_hooks";
import { getSupportedThinkingLevels, type Model, type Api } from "@earendil-works/pi-ai";
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";

const installation = { program: "", profile: "", automatic: true };

const activationEntry = "rdd:activation";
const profileEntry = "rdd:profile";

/** Named profiles are `rdd.<name>.json` beside the default `rdd.json`. */
const profileName = /^[a-z0-9][a-z0-9_-]{0,31}$/;
const namedProfile = (name: string) => join(dirname(installation.profile), `rdd.${name}.json`);
function profileNames() {
  try {
    return readdirSync(dirname(installation.profile))
      .map((file) => /^rdd\.(.+)\.json$/.exec(file)?.[1])
      .filter((name): name is string => name !== undefined && profileName.test(name))
      .sort();
  } catch {
    return [];
  }
}
type Activation = "on" | "off" | "once" | "restore";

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
  /** Model capsules taken from a finite pool once this draw is in effect. */
  models_used?: string[];
};

/** The sampler kept the model and may supply a new effort or strategy. */
type Kept = {
  held: true;
  /** A new thinking level for the held model, drawn for this request. */
  effort?: Level;
  /** The held card with its current guidance, or a new card. */
  strategy?: string;
  guidance?: string;
  seed?: string;
  dimensions?: unknown[];
  dealt?: string[];
};

// committed: applied by this draw. retained: a held draw confirmed or restored
// at a later request. overridden: a native selection replaced the model or level
// after the draw, and RDD leaves it in place until the next draw.
type State = "committed" | "retained" | "overridden";
type Settings = Pick<Decision, "provider" | "model" | "effort">;

type Commitment = {
  decision: Decision;
  time: number;
  // Independent requests that have used this draw.
  requests: number;
  effortAt: number;
  strategyAt: number;
  state: State;
  // A native model or thinking selection changed the settings since the draw.
  selected: boolean;
  // The last response Pi recorded under this commitment used other settings.
  mismatch: boolean;
};

function catalogEntry(model: Model<Api>) {
  return { provider: model.provider, model: model.id, efforts: getSupportedThinkingLevels(model) };
}

function sample(snapshot: object, profile: string | undefined, signal?: AbortSignal): Promise<Decision | Kept | null> {
  return new Promise((resolve, reject) => {
    const child = execFile(
      installation.program,
      ["__pi-draw", installation.profile, ...(profile ? ["--profile", profile] : [])],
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
      time_ms: Date.now(),
      host: "pi",
      event: "request",
      session: ctx.sessionManager.getSessionId(),
      state,
      instrument: "reels",
      dimensions: fresh ? decision?.dimensions ?? [] : [],
      selection: decision
        ? {
          provider: decision.provider, model: decision.model, effort: decision.effort,
          // Restored native settings carry no RDD guidance.
          ...(state === "native" ? {} : { strategy: decision.strategy }),
        }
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

function guide(guidelines: string[], decision: Decision) {
  guidelines.push(
    `RDD approach for this request. ${decision.guidance} Apply this guidance within the user's task, requested output format, repository instructions, and existing permissions.`,
  );
}

export default function rdd(pi: ExtensionAPI) {
  let mode: Activation = installation.automatic ? "on" : "off";
  // The profile this session uses: chosen with /rdd profile, else the one Pi
  // was launched with through RDD_PROFILE, else the default.
  const launched = () => process.env.RDD_PROFILE || undefined;
  let profile = launched();
  let revision = 0;
  let appliedRevision = 0;
  let history = 0;
  let submitted = false;
  let commitment: Commitment | undefined;
  let restore: Settings | undefined;
  // Pi exposes cancellation of a starting run at agent_start.
  let prepared: { decision: Decision; previous: Settings; restoring: boolean } | undefined;
  // Strategy cards dealt in this session when the profile uses a deck.
  let dealt: string[] = [];
  // Model capsules taken in this session when the profile deals models.
  let modelsUsed: string[] = [];
  // Pi delivers selection events for RDD's own setters asynchronously.
  let applying = 0;

  const reset = () => {
    history++;
    submitted = false;
    commitment = undefined;
    restore = undefined;
    prepared = undefined;
    dealt = [];
    modelsUsed = [];
  };
  pi.on("session_start", (_event, ctx) => {
    reset();
    const id = ctx.sessionManager.getSessionId();
    mode = installation.automatic ? "on" : "off";
    profile = launched();
    let modeFound = false;
    let profileFound = false;
    for (const entry of ctx.sessionManager.getEntries().reverse()) {
      if (entry.type !== "custom") continue;
      const saved = entry.data as { session?: string; enabled?: boolean; profile?: string | null } | undefined;
      // Saved choices belong to the session that made them, not to forks.
      if (saved?.session !== id) continue;
      if (!modeFound && entry.customType === activationEntry && typeof saved.enabled === "boolean") {
        mode = saved.enabled ? "on" : "off";
        modeFound = true;
      }
      if (!profileFound && entry.customType === profileEntry && saved.profile !== undefined) {
        profile = saved.profile ?? launched();
        profileFound = true;
      }
      if (modeFound && profileFound) break;
    }
    report(ctx, mode === "off" ? undefined : "RDD ready");
  });
  pi.on("session_tree", (_event, ctx) => {
    reset();
    report(ctx, mode === "off" ? undefined : "RDD ready");
  });

  const holds = (ctx: ExtensionContext, decision: Settings) =>
    ctx.model?.provider === decision.provider
    && ctx.model?.id === decision.model
    && pi.getThinkingLevel() === decision.effort;

  // Set the native model and thinking level, then confirm what Pi reports.
  async function apply(ctx: ExtensionContext, decision: Settings, available: Model<Api>[]) {
    const current = ctx.model!;
    const target = available.find((model) => model.provider === decision.provider && model.id === decision.model);
    if (!target || !getSupportedThinkingLevels(target).includes(decision.effort)) {
      throw new Error("selected settings are outside Pi's available catalog");
    }
    applying++;
    try {
      if ((target.provider !== current.provider || target.id !== current.id) && !await pi.setModel(target)) {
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
    description: "Show or change RDD sampling for this session",
    getArgumentCompletions: (prefix) => ["on", "off", "once", "once --restore", "on --save", "off --save",
      "profile default", ...profileNames().map((name) => `profile ${name}`)]
      .filter((arg) => arg.startsWith(prefix)).map((arg) => ({ value: arg, label: arg })),
    handler: async (args, ctx) => {
      const command = args.trim();
      const words = command.split(/\s+/);
      if (words[0] === "profile") {
        const [, name, flag] = words;
        const save = flag === "--save";
        if (words.length > 3 || (flag !== undefined && !save)
          || (name !== undefined && name !== "default" && !profileName.test(name))) {
          ctx.ui.notify("Use /rdd profile NAME or /rdd profile default, with --save to keep it with the session.", "warning");
          return;
        }
        if (name !== undefined) {
          if (name !== "default" && !existsSync(namedProfile(name))) {
            ctx.ui.notify(`No profile ${namedProfile(name)}. Create it with rdd configure pi --profile ${name}.`, "warning");
            return;
          }
          if (save) {
            if (!ctx.sessionManager.getSessionFile()) {
              ctx.ui.notify("This Pi session has no session file", "warning");
              return;
            }
            pi.appendEntry(profileEntry, { session: ctx.sessionManager.getSessionId(), profile: name });
          }
          if ((profile ?? "default") !== name) {
            profile = name === "default" ? undefined : name;
            // The next request draws under the new profile.
            revision++;
          }
        }
        const others = profileNames().filter((other) => other !== profile);
        // A profile from RDD_PROFILE or a saved choice may have gone since.
        const missing = profile !== undefined && profile !== "default" && !existsSync(namedProfile(profile));
        ctx.ui.notify(`RDD uses profile ${profile ?? "default"} in this session from its next request.`
          + (missing ? ` ${namedProfile(profile!)} does not exist, so requests run unmanaged until you choose another.` : "")
          + (others.length ? ` Others: ${others.join(", ")}.` : ""), missing ? "warning" : "info");
        return;
      }
      if (command === "on" || command === "off" || command === "once"
        || command === "once --restore" || command === "on --save" || command === "off --save") {
        if (command.endsWith(" --save")) {
          if (!ctx.sessionManager.getSessionFile()) {
            ctx.ui.notify("This Pi session has no session file", "warning");
            return;
          }
          pi.appendEntry(activationEntry, {
            session: ctx.sessionManager.getSessionId(),
            enabled: command === "on --save",
          });
        }
        const nextMode = command === "once --restore" ? "restore"
          : command === "once" ? "once" : command.startsWith("on") ? "on" : "off";
        if (mode !== nextMode) {
          mode = nextMode;
          revision++;
        }
      } else if (command) {
        ctx.ui.notify("Use /rdd on, off, once, or profile NAME. Add --save to on, off, or profile, or --restore to once.", "warning");
        return;
      }
      const status = mode === "restore" ? "armed for one request with restoration"
        : mode === "once" ? "armed for one request" : mode;
      ctx.ui.notify(`RDD installed. Sampling for the next request is ${status}.`, "info");
      if (command && ctx.isIdle()) report(ctx, mode === "off" ? undefined : "RDD ready");
    },
  });

  pi.on("input", (event, ctx) => {
    if (ctx.isIdle() && event.streamingBehavior === undefined) {
      submitted = event.source === "interactive" || event.source === "rpc";
    }
  });

  pi.on("agent_start", async (_event, ctx) => {
    const fresh = prepared;
    prepared = undefined;
    if (!fresh) return;
    const { decision, previous, restoring } = fresh;
    if (!holds(ctx, decision)) {
      record(ctx, "overridden");
      report(ctx, "RDD · native override");
      return;
    }
    if (ctx.signal?.aborted) {
      try {
        await apply(ctx, previous, ctx.modelRegistry.getAvailable());
      } catch (error) {
        record(ctx, "unmanaged");
        report(ctx, `RDD could not restore Pi settings. ${error instanceof Error ? error.message : "Unexpected error"}`, true);
      }
      return;
    }
    commitment = { decision, time: performance.now(), requests: 1, effortAt: 1, strategyAt: 1, state: "committed", selected: false, mismatch: false };
    if (restoring) restore = previous;
    dealt = decision.dealt ?? [];
    modelsUsed = decision.models_used ?? [];
    record(ctx, "configured", decision, true);
    report(ctx, describe(commitment));
  });

  pi.on("agent_settled", async (_event, ctx) => {
    prepared = undefined;
    const previous = restore;
    restore = undefined;
    if (previous && commitment) {
      const decision = commitment.decision;
      const canRestore = !commitment.selected && holds(ctx, decision);
      commitment = undefined;
      try {
        if (canRestore) await apply(ctx, previous, ctx.modelRegistry.getAvailable());
        // A restoration names the settings it returned to; an override keeps
        // the draw it replaced, as OpenCode records them.
        if (canRestore) record(ctx, "native", { ...decision, ...previous });
        else record(ctx, "overridden", decision);
      } catch (error) {
        record(ctx, "unmanaged");
        report(ctx, `RDD could not restore Pi settings. ${error instanceof Error ? error.message : "Unexpected error"}`, true);
        return;
      }
    }
    if (mode === "off") report(ctx, undefined);
  });

  pi.on("before_agent_start", async (event, ctx) => {
    const authorized = submitted;
    submitted = false;
    if (!authorized || event.messageType !== "user") return;
    if (revision !== appliedRevision || mode === "off") {
      reset();
      appliedRevision = revision;
    }
    if (mode === "off" || !ctx.model) {
      report(ctx, undefined);
      return;
    }
    const restoring = mode === "restore";
    if (mode === "once" || restoring) mode = "off";
    const requestHistory = history;

    try {
      const current = ctx.model;
      const previous = { provider: current.provider, model: current.id, effort: pi.getThinkingLevel() };
      const scope = ctx.scopedModels;
      const available = ctx.modelRegistry.getAvailable().filter((model) =>
        scope.length === 0 || scope.some(({ model: scoped }) =>
          scoped.provider === model.provider && scoped.id === model.id,
        ),
      );
      const held = commitment?.decision;
      const activeModel = available.find((model) => model.provider === current.provider && model.id === current.id);
      const answer = await sample({
        current: activeModel ? catalogEntry(activeModel) : null,
        models: available.map(catalogEntry),
        elapsed_seconds: commitment ? (performance.now() - commitment.time) / 1000 : null,
        requests_since: commitment ? commitment.requests : null,
        effort_requests_since: commitment ? commitment.requests - commitment.effortAt + 1 : null,
        strategy_requests_since: commitment ? commitment.requests - commitment.strategyAt + 1 : null,
        retained: held
          ? { provider: held.provider, model: held.model, effort: held.effort, strategy: held.strategy }
          : null,
        dealt,
        models_used: modelsUsed,
      }, profile, ctx.signal);
      const kept = answer !== null && "held" in answer ? answer : undefined;
      const decision = kept ? null : answer as Decision | null;
      if (requestHistory !== history || ctx.signal?.aborted) return;
      if (!holds(ctx, previous)) {
        commitment = undefined;
        record(ctx, "overridden");
        report(ctx, "RDD · native override");
        return;
      }
      if (decision) {
        commitment = undefined;
        await apply(ctx, decision, available);
        if (requestHistory !== history) return;
        prepared = { decision, previous, restoring };
        guide(event.systemPromptOptions.promptGuidelines, decision);
        return;
      }
      if (commitment) {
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
          // A newly drawn level replaces the held one, which may be gone.
          const decision = kept?.effort !== undefined
            ? { ...restoring.decision, effort: kept.effort } : restoring.decision;
          await apply(ctx, decision, available);
          if (requestHistory !== history || ctx.signal?.aborted) return;
          commitment = { ...restoring, decision, state: "retained" };
        }
        commitment.mismatch = false;
      } else {
        throw new Error("sampler held a draw that this session does not have");
      }
      // The model stays, with either held or newly drawn effort and strategy.
      const card = kept?.dimensions !== undefined && commitment.state !== "overridden";
      if (kept) {
        // A native choice since the draw keeps its level.
        const effort = commitment.state === "overridden" ? undefined : kept.effort;
        if (effort !== undefined && effort !== commitment.decision.effort) {
          await apply(ctx, { ...commitment.decision, effort }, available);
          if (requestHistory !== history || ctx.signal?.aborted) return;
        }
        commitment.decision = {
          ...commitment.decision,
          ...(effort !== undefined ? { effort } : {}),
          ...(kept.strategy !== undefined && kept.guidance !== undefined
            ? { strategy: kept.strategy, guidance: kept.guidance } : {}),
        };
        if (effort !== undefined) commitment.effortAt = commitment.requests;
        // A card sent with the request is played, override or not.
        if (kept.dealt) dealt = kept.dealt;
        if (kept.seed !== undefined) commitment.strategyAt = commitment.requests;
      }
      report(ctx, describe(commitment));
      if (card) {
        // A renewal gate alone kept the draw; nothing new was configured.
        const gateOnly = kept!.dimensions!.every((dimension) => (dimension as { name?: string }).name === "renewal");
        record(ctx, gateOnly ? "held" : "configured",
          { ...commitment.decision, dimensions: kept!.dimensions, seed: kept!.seed }, true);
      } else {
        record(ctx, commitment.state === "overridden" ? "overridden" : "held", commitment.decision);
      }
      guide(event.systemPromptOptions.promptGuidelines, commitment.decision);
    } catch (error) {
      if (requestHistory !== history || ctx.signal?.aborted) return;
      // Leave the request to Pi and show it as unmanaged rather than keep an old draw.
      commitment = undefined;
      report(ctx, `RDD unmanaged. ${error instanceof Error ? error.message : "Unexpected error"}`, true);
      record(ctx, "unmanaged");
    }
  });
}
