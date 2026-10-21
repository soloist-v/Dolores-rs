import { openUrl as tauriOpenUrl } from "@tauri-apps/plugin-opener";
import { isDesktop } from "./desktop";
async function openUrl(href: string) {
  if (isDesktop) return tauriOpenUrl(href);
  const url = new URL(href, location.href);
  if (["http:", "https:", "mailto:"].includes(url.protocol))
    window.open(url.href, "_blank", "noopener,noreferrer");
}

export async function openMarkdownLink(href: string) {
  try {
    await openUrl(href);
  } catch (caught) {
    console.warn("failed to open markdown link", caught);
  }
}

export async function copyTextToClipboard(text: string): Promise<boolean> {
  if (!text.trim()) {
    return false;
  }
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.setAttribute("readonly", "true");
    textarea.style.position = "fixed";
    textarea.style.left = "-9999px";
    try {
      document.body.appendChild(textarea);
      textarea.select();
      return document.execCommand("copy");
    } catch {
      return false;
    } finally {
      textarea.remove();
    }
  }
}

export async function copyImageToClipboard(
  src: string,
  imageElement: HTMLImageElement | null,
) {
  if (!navigator.clipboard?.write || typeof ClipboardItem === "undefined") {
    throw new Error("Image clipboard is not supported in this webview.");
  }

  const blob = await imageBlobForClipboard(src, imageElement);
  await navigator.clipboard.write([
    new ClipboardItem({
      [blob.type || "image/png"]: blob,
    }),
  ]);
}

export async function imageBlobForClipboard(
  src: string,
  imageElement: HTMLImageElement | null,
): Promise<Blob> {
  if (
    imageElement?.complete &&
    imageElement.naturalWidth > 0 &&
    imageElement.naturalHeight > 0
  ) {
    try {
      return await imageElementToPngBlob(imageElement);
    } catch (caught) {
      console.warn("failed to copy rendered image via canvas", caught);
    }
  }

  const response = await fetch(src);
  if (!response.ok) {
    throw new Error(`Failed to load image: ${response.status}`);
  }
  const blob = await response.blob();
  if (blob.type === "image/png") {
    return blob;
  }

  try {
    return await blobToPngBlob(blob);
  } catch (caught) {
    console.warn("failed to convert image blob to png", caught);
    if (blob.type.startsWith("image/")) {
      return blob;
    }
    throw caught;
  }
}

export function imageElementToPngBlob(
  imageElement: HTMLImageElement,
): Promise<Blob> {
  const canvas = document.createElement("canvas");
  canvas.width = imageElement.naturalWidth;
  canvas.height = imageElement.naturalHeight;
  const context = canvas.getContext("2d");
  if (!context) {
    throw new Error("Canvas is unavailable.");
  }
  context.drawImage(imageElement, 0, 0);
  return canvasToPngBlob(canvas);
}

export async function blobToPngBlob(blob: Blob): Promise<Blob> {
  const url = URL.createObjectURL(blob);
  try {
    const image = await loadImage(url);
    return await imageElementToPngBlob(image);
  } finally {
    URL.revokeObjectURL(url);
  }
}

export function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const image = new window.Image();
    image.onload = () => resolve(image);
    image.onerror = () => reject(new Error("Failed to decode image."));
    image.src = src;
  });
}

export function canvasToPngBlob(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) {
        resolve(blob);
      } else {
        reject(new Error("Failed to encode image."));
      }
    }, "image/png");
  });
}
