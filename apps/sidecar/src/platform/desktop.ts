import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, Window } from "@tauri-apps/api/window";
export const isDesktop = isTauri();
const browserWindow = new Proxy(
  { label: "browser" },
  {
    get(target, key) {
      if (key === "label") return target.label;
      if (key === "scaleFactor") return async () => 1;
      if (key === "outerPosition") return async () => ({ x: 0, y: 0 });
      if (key === "outerSize")
        return async () => ({ width: innerWidth, height: innerHeight });
      if (key === "isMaximized" || key === "isFullscreen")
        return async () => false;
      if (
        key === "onResized" ||
        key === "onMoved" ||
        key === "onCloseRequested"
      )
        return async () => () => {};
      return async () => {};
    },
  },
) as unknown as Window;
export const desktopWindow = isDesktop ? getCurrentWindow() : browserWindow;
