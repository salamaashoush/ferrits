import { Window, type WindowCapability } from "ferrits:window";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}
function validCapability(value: WindowCapability): boolean {
  return value === "requestable" || value === "restricted" || value === "unavailable" || value === "unknown";
}

const window = new Window({ width: 100, height: 80, visible: false });
const peer = new Window({ width: 90, height: 70, visible: false });
try {
  const caps = window.capabilities;
  check(caps.backend.length > 0, "window backend is named");
  for (const feature of [caps.positioning, caps.decorations, caps.alwaysOnTop, caps.minimize,
    caps.maximize, caps.opacity, caps.fullscreen, caps.pointerLock, caps.clipboardRead,
    caps.clipboardWrite, caps.cursor]) check(validCapability(feature), "capability has an explicit state");
  if (caps.backend === "browser") {
    check(!caps.nativeWindow && !caps.monitorEnumeration, "browser does not claim native windows or monitor enumeration");
    check(caps.positioning === "unavailable" && caps.minimize === "unavailable", "desktop-only controls are unavailable");
  } else {
    check(caps.nativeWindow && caps.monitorEnumeration, "native monitor enumeration");
    if (caps.backend === "wayland") check(caps.positioning === "unavailable", "Wayland has no window positioning");
  }
  const monitors = window.monitors();
  check(monitors.length > 0, "at least the current monitor is exposed");
  let current = 0;
  for (const monitor of monitors) {
    check(monitor.width > 0 && monitor.height > 0, "monitor dimensions");
    check(Number.isFinite(monitor.x) && Number.isFinite(monitor.y), "monitor coordinates");
    check(monitor.scale >= 0 && monitor.refreshRate >= 0, "monitor scale and rate");
    check(typeof monitor.positionKnown === "boolean" && typeof monitor.workAreaKnown === "boolean", "monitor metadata availability");
    if (monitor.current) current++;
    if (caps.backend === "browser") check(monitor.id === 0 && monitor.refreshRate === 0, "unknown browser identity and refresh rate remain unknown");
  }
  check(current === 1, "one current monitor");
  const retainedName = monitors[0]!.name;
  const retainedWidth = monitors[0]!.width;
  window.monitors();
  check(monitors[0]!.name === retainedName && monitors[0]!.width === retainedWidth, "monitor snapshots own their data");

  check(window.cursor === "default" && peer.cursor === "default", "cursor defaults are per owner");
  if (caps.backend !== "dummy" && caps.backend !== "offscreen") {
    window.cursor = "pointer";
    peer.cursor = "text";
    check(window.cursor === "pointer" && peer.cursor === "text", "cursor selection is per window");
    window.cursor = "none";
    check(window.cursor === "none" && peer.cursor === "text", "hiding one cursor preserves its peer");
    window.cursor = "crosshair";
    check(window.cursor === "crosshair", "cursor can be restored after hiding");
  }
  window.close();
  let closed = false;
  try { window.monitors(); } catch (error) { closed = error instanceof Error; }
  check(closed, "closed window monitor query fails");
  check(peer.monitors().length > 0, "closing one window preserves the peer monitor query");
} finally {
  window.close();
  peer.close();
}
console.log("window platform: ok");
