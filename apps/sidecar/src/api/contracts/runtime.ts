import type { ToolOrigin } from "../../app/toolPresentation";

export type ToolWorkState = {
  invocation_id: string;
  request_id: string;
  scope_id: string;
  run_id: string;
  tool_call_id: string;
  tool_name: string;
  phase: string;
  resources: [string, number][];
  admitted_at: string;
  started_at: string | null;
  settled_at: string | null;
};

export type ToolRuntimeState = {
  scopeId: string;
  viewRevision: number;
  tools: {
    name: string;
    origin: ToolOrigin;
    execution: "client" | "provider";
    unavailable: string | null;
  }[];
  runtime: {
    runtime_id: string;
    revision: number;
    phase: string;
    active: ToolWorkState[];
    recent: ToolWorkState[];
    resources: {
      id: string;
      generation: number;
      phase: string;
      leases: number;
      error: string | null;
    }[];
    shutdown: {
      runtime_id: string;
      complete: boolean;
      errors: string[];
      active_work: number;
    } | null;
  };
};
