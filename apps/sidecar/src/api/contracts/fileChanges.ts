export type ChangedFile = {
  path: string;
  kind: "added" | "modified";
  additions: number;
  deletions: number;
  interrupted: boolean;
};
export type RunFileChanges = {
  runId: string;
  files: ChangedFile[];
  additions: number;
  deletions: number;
  unsettledCount: number;
};
export type FileDiff = {
  patch: string;
  truncated: boolean;
  interrupted: boolean;
};
