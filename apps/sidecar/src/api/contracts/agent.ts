export type StopReceipt =
  | "accepted_local"
  | "already_stopping"
  | "already_finalizing"
  | "already_finished";

export type InputReceipt = {
  input_id: string;
  run_id: string;
  command_key: string;
  fingerprint: string;
  sequence: number;
  origin: InputOrigin;
  effect: "steer" | "cooperate";
};
export type InputOrigin =
  | { kind: "user" }
  | { kind: "delegation"; parent_agent: string; scope_id: string }
  | {
      kind: "agent";
      sender_agent: string;
      sender_run: string;
      sender_work: string;
      scope_id: string;
      in_reply_to: string | null;
    }
  | {
      kind: "runtime_notice";
      child_agent: string;
      child_run: string;
      scope_id: string;
    };

export type EndIntent =
  | { kind: "completed" }
  | {
      kind: "interrupted";
      detail: "user" | "parent" | "shutdown" | "superseded" | "process_lost";
    }
  | { kind: "failed"; detail: { kind: string; message: string } }
  | { kind: "limited"; detail: string };

export type RunOutcome = {
  run_id: string;
  intent: EndIntent;
  final_answer: string;
  answer_message_ids: string[];
  steps: number;
  cleanup_errors: string[];
  unknown_effects: string[];
};

export type RunSnapshot = {
  run_id: string;
  state:
    | { state: "queued" }
    | {
        state: "active";
        stage:
          | "preparing"
          | "calling_model"
          | "executing_tools"
          | "awaiting_input"
          | "awaiting_messages"
          | "joining_children"
          | "recovering";
      }
    | { state: "draining"; intent: EndIntent }
    | { state: "finished"; outcome: RunOutcome };
  pending_inputs: number;
  input_watermark: number;
  active_work: number;
};

export type InputResolution = {
  sessionId: string;
  receipt: InputReceipt;
  status: "accepted" | "applied" | "not_applied";
  reason: string | null;
};
