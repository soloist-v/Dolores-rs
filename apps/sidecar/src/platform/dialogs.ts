import {
  open as tauriOpen,
  type OpenDialogOptions,
} from "@tauri-apps/plugin-dialog";
import { isDesktop } from "./desktop";
export async function open(
  options: OpenDialogOptions,
): Promise<string | string[] | null> {
  return isDesktop ? tauriOpen(options) : null;
}
export function chooseBrowserFiles(accept: string): Promise<File[]> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = accept;
    input.multiple = true;
    input.addEventListener(
      "change",
      () => resolve(Array.from(input.files ?? [])),
      { once: true },
    );
    input.addEventListener("cancel", () => resolve([]), { once: true });
    input.click();
  });
}
