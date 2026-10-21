export type StyleProperties = Record<string, string | number | undefined>;
export type MouseEventFor<T = HTMLElement> = MouseEvent & { currentTarget: T };
export type PointerEventFor<T = HTMLElement> = PointerEvent & {
  currentTarget: T;
};
export type KeyboardEventFor<T = HTMLElement> = KeyboardEvent & {
  currentTarget: T;
};
export type ClipboardEventFor<T = HTMLElement> = ClipboardEvent & {
  currentTarget: T;
};
export type CompositionEventFor<T = HTMLElement> = CompositionEvent & {
  currentTarget: T;
};
export type FormEventFor<T = HTMLElement> = SubmitEvent & { currentTarget: T };
const unitless = new Set([
  "opacity",
  "zIndex",
  "fontWeight",
  "lineHeight",
  "flex",
  "flexGrow",
  "flexShrink",
  "order",
  "scale",
]);
export function styleString(style: Record<string, unknown> | undefined) {
  return Object.entries(style ?? {})
    .filter(([, value]) => value != null)
    .map(([name, value]) => {
      const cssName = name.startsWith("--")
        ? name
        : name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
      return `${cssName}:${typeof value === "number" && value !== 0 && !unitless.has(name) && !name.startsWith("--") ? `${value}px` : value}`;
    })
    .join(";");
}
export function elementRef<T extends HTMLElement>(
  node: T,
  callback: (node: T | null) => void,
) {
  callback(node);
  return { destroy: () => callback(null) };
}

export function focusElement(node: HTMLElement) {
  const frame = requestAnimationFrame(() =>
    node.focus({ preventScroll: true }),
  );
  return { destroy: () => cancelAnimationFrame(frame) };
}
export function portal(node: HTMLElement) {
  (document.querySelector(".sidecar-shell") ?? document.body).appendChild(node);
  return { destroy: () => node.remove() };
}

/** Keep keyboard focus inside an open dialog and restore it when closed. */
export function dialogFocus(node: HTMLElement) {
  const previous = document.activeElement;
  const focusable = () =>
    Array.from(
      node.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), a[href], [tabindex="0"]',
      ),
    ).filter((element) => element.getClientRects().length > 0);
  const frame = requestAnimationFrame(() =>
    (focusable()[0] ?? node).focus({ preventScroll: true }),
  );
  function trapTab(event: KeyboardEvent) {
    if (event.key !== "Tab") return;
    const elements = focusable(),
      first = elements[0],
      last = elements.at(-1);
    if (!first) {
      event.preventDefault();
      node.focus();
      return;
    }
    if (
      event.shiftKey &&
      (document.activeElement === first || document.activeElement === node)
    ) {
      event.preventDefault();
      last?.focus();
    } else if (
      !event.shiftKey &&
      (document.activeElement === last || document.activeElement === node)
    ) {
      event.preventDefault();
      first.focus();
    }
  }
  node.addEventListener("keydown", trapTab);
  return {
    destroy() {
      cancelAnimationFrame(frame);
      node.removeEventListener("keydown", trapTab);
      if (previous instanceof HTMLElement && previous.isConnected)
        previous.focus({ preventScroll: true });
    },
  };
}
