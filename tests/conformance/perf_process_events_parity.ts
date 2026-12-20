// Wave 5B conformance: Web Event.{target, currentTarget, composedPath},
// MessageEvent.{source, ports}, process.report properties & writeReport,
// process.{set,has}UncaughtExceptionCaptureCallback, process.connected,
// performance.{nodeTiming, toJSON}, IntervalHistogram.{percentilesBigInt, toJSON},
// and perf_hooks.createHistogram.

import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as ph from "node:perf_hooks";

// 1. Event.target, currentTarget, composedPath & MessageEvent.source, ports
const et = new EventTarget();
const ev = new Event("ping");
console.log("before dispatch:", ev.target === null, ev.currentTarget === null, ev.composedPath().length);
et.addEventListener("ping", (e) => {
  console.log(
    "during dispatch:",
    e.target === et,
    e.currentTarget === et,
    e.composedPath().length,
    e.composedPath()[0] === et,
  );
});
et.dispatchEvent(ev);
console.log("after dispatch:", ev.target === et, ev.currentTarget === null, ev.composedPath().length);

// 2. process.connected & uncaughtExceptionCaptureCallback
console.log("process.connected:", process.connected);
console.log("hasUncaught init:", process.hasUncaughtExceptionCaptureCallback());
process.setUncaughtExceptionCaptureCallback((_err: Error) => {});
console.log("hasUncaught set:", process.hasUncaughtExceptionCaptureCallback());
process.setUncaughtExceptionCaptureCallback(null);
console.log("hasUncaught cleared:", process.hasUncaughtExceptionCaptureCallback());

// 3. process.report properties & writeReport
console.log("report defaults:", {
  compact: process.report.compact,
  directory: process.report.directory,
  filename: process.report.filename,
  signal: process.report.signal,
  reportOnFatalError: process.report.reportOnFatalError,
  reportOnSignal: process.report.reportOnSignal,
  reportOnUncaughtException: process.report.reportOnUncaughtException,
  excludeNetwork: process.report.excludeNetwork,
  excludeEnv: process.report.excludeEnv,
});
process.report.compact = true;
console.log("report compact after set:", process.report.compact);
process.report.compact = false;
const prevCwd = process.cwd();
const reportDir = fs.mkdtempSync(path.join(os.tmpdir(), "ferrits-report-"));
process.chdir(reportDir);
const reportPath = "report.json";
const written = process.report.writeReport(reportPath);
console.log("writeReport path matches:", written === reportPath, "exists:", fs.existsSync(reportPath));
const parsed = JSON.parse(fs.readFileSync(reportPath, "utf8")) as { header: { processId: number } };
console.log("report header pid matches:", parsed.header.processId === process.pid);
process.chdir(prevCwd);
fs.rmSync(reportDir, { recursive: true, force: true });

// 4. performance.nodeTiming & performance.toJSON()
const nt = performance.nodeTiming;
console.log("nodeTiming:", nt.name, nt.entryType, nt.startTime, nt.duration >= 0);
const pj = performance.toJSON();
console.log("perf toJSON:", Object.keys(pj), pj.timeOrigin > 0, pj.nodeTiming.name);

// 5. IntervalHistogram.percentilesBigInt & toJSON()
const ih = ph.monitorEventLoopDelay({ resolution: 10 });
ih.enable();
ih.disable();
console.log("ih percentilesBigInt is Map:", ih.percentilesBigInt instanceof Map);
const ihJson = ih.toJSON();
console.log("ih toJSON count:", ihJson.count, "exceeds:", ihJson.exceeds);

// 6. perf_hooks.createHistogram
const h = ph.createHistogram();
h.record(10);
h.record(20);
h.record(30);
console.log("hist stats:", h.count, h.countBigInt, h.min, h.max, h.mean, h.percentile(50), h.percentile(100));
console.log("hist percentilesBigInt:", h.percentilesBigInt);
h.reset();
console.log("hist reset count:", h.count);
