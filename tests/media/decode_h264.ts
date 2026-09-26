// H.264 as a page decodes it, which on a machine without a hardware decoder
// Chrome is using is FFmpeg's decoder, and here is the machine's own through
// VA-API: libx264 encodes of a 320 by 240 test pattern in baseline, main
// with a pyramid of B-frames, and high with an 8x8 transform, a custom
// quantizer matrix, weighted prediction and two slices, and one cropped to
// 320 by 180 with a colour space and a pixel aspect in its VUI. Each is
// decoded in the AVC format with its avcC and again as Annex B, every frame
// compared byte for byte, and the refusals a page words are held to it. The
// streams are that large because the hardware has a minimum, and a smaller
// one fails here where a page's software decoder takes it.
// hardware: vaapi

function b64(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

// FNV-1a over the bytes, kept to 32 bits at every step.
function digest(bytes: Uint8Array): string {
  let h = 2166136261;
  for (let i = 0; i < bytes.length; i++) h = Math.imul(h ^ bytes[i]!, 16777619) >>> 0;
  return h.toString(16).padStart(8, "0");
}

function rect(r: DOMRectReadOnly | null): string {
  return r === null ? "null" : `${r.x},${r.y},${r.width}x${r.height}`;
}

async function describe(label: string, f: VideoFrame): Promise<void> {
  const own = new Uint8Array(f.allocationSize());
  await f.copyTo(own);
  const rgbaOptions: VideoFrameCopyToOptions = { format: "RGBA" };
  const rgba = new Uint8Array(f.allocationSize(rgbaOptions));
  await f.copyTo(rgba, rgbaOptions);
  console.log(label, f.format, f.codedWidth, f.codedHeight, rect(f.visibleRect), f.displayWidth, f.displayHeight,
    f.timestamp, f.duration, JSON.stringify(f.colorSpace.toJSON()), digest(own), digest(rgba));
}

interface Stream {
  label: string;
  codec: string;
  avcC: string;
  // Each sample in decode order: its presentation time, whether it is a
  // key frame, and its length-prefixed units.
  packets: [number, boolean, string][];
}

// The avcC's parameter sets in front of the first sample and every length
// swapped for a start code, which is the stream as Annex B.
function annexB(s: Stream): Uint8Array[] {
  const avcc = b64(s.avcC);
  const sets: Uint8Array[] = [];
  let at = 5;
  const sps = avcc[at++]! & 0x1f;
  for (let i = 0; i < sps; i++) {
    const n = (avcc[at]! << 8) | avcc[at + 1]!;
    sets.push(avcc.subarray(at + 2, at + 2 + n));
    at += 2 + n;
  }
  const pps = avcc[at++]!;
  for (let i = 0; i < pps; i++) {
    const n = (avcc[at]! << 8) | avcc[at + 1]!;
    sets.push(avcc.subarray(at + 2, at + 2 + n));
    at += 2 + n;
  }
  return s.packets.map(([, , data], index) => {
    const bytes = b64(data);
    const units: Uint8Array[] = index === 0 ? [...sets] : [];
    for (let i = 0; i + 4 <= bytes.length;) {
      const n = ((bytes[i]! << 24) | (bytes[i + 1]! << 16) | (bytes[i + 2]! << 8) | bytes[i + 3]!) >>> 0;
      units.push(bytes.subarray(i + 4, i + 4 + n));
      i += 4 + n;
    }
    const size = units.reduce((sum, u) => sum + 4 + u.length, 0);
    const out = new Uint8Array(size);
    let w = 0;
    for (const u of units) {
      out.set([0, 0, 0, 1], w);
      out.set(u, w + 4);
      w += 4 + u.length;
    }
    return out;
  });
}

async function run(s: Stream, annex: boolean): Promise<void> {
  const label = `${s.label}${annex ? " annexb" : ""}`;
  const got: VideoFrame[] = [];
  let failure = "";
  const decoder = new VideoDecoder({ output: (f) => got.push(f), error: (e) => { failure = `${e.name} ${e.message}`; } });
  const config: VideoDecoderConfig = annex ? { codec: s.codec } : { codec: s.codec, description: b64(s.avcC) };
  console.log(label, "supported", (await VideoDecoder.isConfigSupported(config)).supported);
  decoder.configure(config);
  const data = annex ? annexB(s) : s.packets.map(([, , d]) => b64(d));
  for (let i = 0; i < s.packets.length; i++) {
    const [timestamp, key] = s.packets[i]!;
    decoder.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp, duration: 40000, data: data[i]! }));
  }
  await decoder.flush().catch((e: DOMException) => console.log(label, "flush", e.name, e.message));
  console.log(label, "outputs", got.length, failure);
  for (let i = 0; i < got.length; i++) {
    await describe(`${label} ${i}`, got[i]!);
    got[i]!.close();
  }
  decoder.close();
}

function tryIt(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "returned");
  } catch (e) {
    const err = e as Error;
    console.log(label, err.name, err.message);
  }
}

const STREAMS: Stream[] = [
  {
    label: "base",
    codec: "avc1.42C00D",
    avcC:
      "AULADf/hABhnQsAN2QFB+wEQAAADABAAAAMDIPFCpIABAAVoy4PLIA==",
    packets: [
      [0, true,
        "AAACbwYF//9r3EXpvebZSLeWLNgg2SPu73gyNjQgLSBjb3JlIDE2NSByMzIyMiBiMzU2MDVhIC0gSC4yNjQvTVBFRy00IEFWQyBj" +
        "b2RlYyAtIENvcHlsZWZ0IDIwMDMtMjAyNSAtIGh0dHA6Ly93d3cudmlkZW9sYW4ub3JnL3gyNjQuaHRtbCAtIG9wdGlvbnM6IGNh" +
        "YmFjPTAgcmVmPTMgZGVibG9jaz0xOjA6MCBhbmFseXNlPTB4MToweDExMSBtZT1oZXggc3VibWU9NyBwc3k9MSBwc3lfcmQ9MS4w" +
        "MDowLjAwIG1peGVkX3JlZj0xIG1lX3JhbmdlPTE2IGNocm9tYV9tZT0xIHRyZWxsaXM9MSA4eDhkY3Q9MCBjcW09MCBkZWFkem9u" +
        "ZT0yMSwxMSBmYXN0X3Bza2lwPTEgY2hyb21hX3FwX29mZnNldD0tMiB0aHJlYWRzPTcgbG9va2FoZWFkX3RocmVhZHM9MSBzbGlj" +
        "ZWRfdGhyZWFkcz0wIG5yPTAgZGVjaW1hdGU9MSBpbnRlcmxhY2VkPTAgYmx1cmF5X2NvbXBhdD0wIGNvbnN0cmFpbmVkX2ludHJh" +
        "PTAgYmZyYW1lcz0wIHdlaWdodHA9MCBrZXlpbnQ9MzAga2V5aW50X21pbj0zIHNjZW5lY3V0PTQwIGludHJhX3JlZnJlc2g9MCBy" +
        "Y19sb29rYWhlYWQ9MzAgcmM9Y3JmIG1idHJlZT0xIGNyZj0yMy4wIHFjb21wPTAuNjAgcXBtaW49MCBxcG1heD02OSBxcHN0ZXA9" +
        "NCBpcF9yYXRpbz0xLjQwIGFxPTE6MS4wMACAAAARKGWIhB3xCIrBgQh+AupAAdV/gAcszRCi4qm7/L7lpMs/i/+9XmaRRrD5FxU6" +
        "Q5uiX/QsVo0FzP511qwkXi5q9WbDROb6vUPIkowGs/vlDjJrMBZf74EAECGPCAV4AIAE+ySHjGvD6AnKjg+h5/84ElxCg0VAmKv0" +
        "P4I1jhITEPz8Ftsw3CiKgI/i1F/ctJlm3F/8HwAOWZoijQak7/VqwkXn2rwZlaNGFq9Q8iSjAfn98csmmaQdQV5IiibT1pXQaM8N" +
        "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"],
      [40000, false,
        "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" +
        "/4fwtbIvb/5/xfnhDG+fzQ=="],
      [80000, false,
        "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"],
      [120000, false,
        "AAAE2EGaYC3q/UL9ghfxPC4RDmAnFCuNIBNeqPRs/OTW/O/4I+p1bcJRcMR4SCNTAhGjM9QCq8LZEKimHP/M3Rf7BL+KVJ3pvj4H" +
        "SP7b3jaD74ARO27Su3RGEsIakRcbukFZ+hHahCDGG4oxLxRnvAaEACcRX4HjJcxBf/BFOcBbBkpf+sDBGxB93w97l8EHDQRhMEnC" +
        "H0u2vBCE6VY0Ihw0Eux394CUnOBmvvZz+EuuX8AMf6nn63hswBFNYzyGu+d7bBGmOxt9/9PIi0/NuFy5mC8zDfogln8vwCIWiZ9e" +
        "mctGjMvdxuxg6+OJfBpJBjr44l7GVJIPjjEIcCrEmEKp55LyTR17zw4KyAcENtQTzxdyMX1edl5AKiGzVR0PuVy+rwgv4NvhWpsk" +
        "x3SJPx7w4nGNr/l8aEARhICVBVD5MuODrwseK3g0LshtBEfbxn+TQAopnBM7/al+CTBEEYRCufN34mf4q/1gZODDmxw08e59A+/4" +
        "CLM52Vg9gkgju6tGSc6BXvUI/CMNgmwHtrsAU/ABPNW0pr7//ABt3qtezz/iECf4R+EfhFAgfeKwQolfBDv4L5njoRhkhypB188U" +
        "72AiREMJ4JLX/XP+EbeQ+ke+/4n6vkXBDDHwQ9QHDGfOsR64IfghzsFMT89wdWXwl/QInfBCra4K/O8/xrx2CFZfBD8EOdgjk+MO" +
        "sR8UX+CDIMDgKJQBETigLS/wAd0T13fv/VKtBuNRzBtwPSLwpyG9jyD8+XwiaOfJKj2jb/c/7cL8w8NBqHyU4LkB6StD/L+BN70o" +
        "Yckqa+3ah4LdKgH9oXDixJkE93DK4cwn7DkH5vVKbuf6vl8OeXgHAPwIym89wCIdEz69CC0yy+ZB+Z/xC/hvn8BoDcBLTa578AkG" +
        "RsuveYn0+gRYocF+WwmJ6kHTugsa2lIMr4DjXr7dUUXvf7+TGBv8UgLf3vG66TLJC3CLWzQGEa65/f+5Nv6ocS+/Kru1751q3bj4" +
        "GbaxKgHsdQ5cW97e/mBTfv/5In7uQOnNLBh8deYZhiDmK4GC/HGFJ8FHfQ2iU5/Xp+ADYklj+1fS2jkwX1PJIufyzGiUb+BLS6Ng" +
        "U0ULAOt/SPteAlM9319C+38/i3Ijy//VJwO0yiJAYeDQMQceZgaibcw41zsBjI8D46PWIB0sa1KI/d+fliYntB5C+mHsZAqzH8BJ" +
        "2lz34BKZtF17hTiEXHvAhZDzAIztJ9e/4Ayq2SHVe82wRBqD58tQSj/+7ZqUzUZRu717rUxgf/58wNP3/ye3iaamh7EqelX/FCLp" +
        "r03/2+C6Tv0vWlXx9YX+h64jMx08rXxuy0wHRW2sfuvtf4B9/E8/etCzB3WAK0FZUv926T+m5GZQX6ERPnelDuK+mldHp3GH2tfP" +
        "2R/rbXijPyZ/FIcVNv6tj19g5PvlMXEQ9J/ehXl4XxZ3L+VcdjQR9z86fkdS+7mQA94CtWeR9CsteVTdnd/4Bd0CkZHezpPeomQv" +
        "BfUF5tDtU+1qLcu56bv6opI0jw2rcV75feXnFqGU3v/nEIO4hYht4qGgUJeXsrW56/mFHl1f85ftNiVDNsmQOSePL9QTa461/qGi" +
        "hHwHItQKMaBoWgaOiDGNBV+LD6+G7n7IUMmgRyqFBguvzC97f/wf+K+FPjo="],
    ],
  },
  {
    label: "mainb",
    codec: "avc1.4D400D",
    avcC:
      "AU1ADf/hABhnTUAN7KCg/YCIAAADAAgAAAMBkHihTLABAAVo6+PLIA==",
    packets: [
      [0, true,
        "AAACrAYF//+o3EXpvebZSLeWLNgg2SPu73gyNjQgLSBjb3JlIDE2NSByMzIyMiBiMzU2MDVhIC0gSC4yNjQvTVBFRy00IEFWQyBj" +
        "b2RlYyAtIENvcHlsZWZ0IDIwMDMtMjAyNSAtIGh0dHA6Ly93d3cudmlkZW9sYW4ub3JnL3gyNjQuaHRtbCAtIG9wdGlvbnM6IGNh" +
        "YmFjPTEgcmVmPTMgZGVibG9jaz0xOjA6MCBhbmFseXNlPTB4MToweDExMSBtZT1oZXggc3VibWU9NyBwc3k9MSBwc3lfcmQ9MS4w" +
        "MDowLjAwIG1peGVkX3JlZj0xIG1lX3JhbmdlPTE2IGNocm9tYV9tZT0xIHRyZWxsaXM9MSA4eDhkY3Q9MCBjcW09MCBkZWFkem9u" +
        "ZT0yMSwxMSBmYXN0X3Bza2lwPTEgY2hyb21hX3FwX29mZnNldD0tMiB0aHJlYWRzPTcgbG9va2FoZWFkX3RocmVhZHM9MSBzbGlj" +
        "ZWRfdGhyZWFkcz0wIG5yPTAgZGVjaW1hdGU9MSBpbnRlcmxhY2VkPTAgYmx1cmF5X2NvbXBhdD0wIGNvbnN0cmFpbmVkX2ludHJh" +
        "PTAgYmZyYW1lcz0zIGJfcHlyYW1pZD0yIGJfYWRhcHQ9MSBiX2JpYXM9MCBkaXJlY3Q9MSB3ZWlnaHRiPTEgb3Blbl9nb3A9MCB3" +
        "ZWlnaHRwPTIga2V5aW50PTMwIGtleWludF9taW49MyBzY2VuZWN1dD00MCBpbnRyYV9yZWZyZXNoPTAgcmNfbG9va2FoZWFkPTMw" +
        "IHJjPWNyZiBtYnRyZWU9MSBjcmY9MjMuMCBxY29tcD0wLjYwIHFwbWluPTAgcXBtYXg9NjkgcXBzdGVwPTQgaXBfcmF0aW89MS40" +
        "MCBhcT0xOjEuMDAAgAAAEDtliIQAV9T+tZ43B6Tc603Q1MAIq9/iEEmA36qbSlnSiWPPGY52ZGPamora7oDO1d1FNEkAmmpFEHBP" +
        "+Z4LD0wzSa+YgLKvgjwBon7cn/vAIXu1/jwnRdxIWdoukC2iP1bCxz4brvO+85lgl1/EA7fqdrdgItk5yREGYFgKca6g3awaezcp" +
        "glbuDzqV6ukZzbo6gsJIa+zvQ5L9XMEjiQxgk1ovq7BkHV00WRZsYXd3MEXTbBZO5Mqd8EQR4LGyv2UhU7/o8dck2+c7dwoddR0E" +
        "TaA24lgDX+6gBJMofWCAe8PZcvDfriUbhUZqSJG7a6P9oZjGcVbfhRpLJgwgDXFHIQnku2X/D/jhmQTcuNzArzbyYxdUM4kP9Akp" +
        "eAL8X9CjWBHfQ8+cNKsdud8lKKBzC6Jq5Xy81bozAzrYCwilYFr5voh1Gm2hCratyKf6pwNxgUo0B3OwPjGTKN3E8n+zDSTx0kra" +
        "il57qyiuIrIjRv2ZmLK110GNvz+0Cmaso8AgGf67Mw0bY9QZBCYOOqCHeFnYaVo76umRicu5DrsmNX6k4KAGCjE8pzhUHZzZEFaY" +
        "uAayFCyj/aP9V5970DKJGk8CUrpsDpxrOBqJJDdwGSD1CrZAmx9SxjpRbEGA2iC6zzJhqWhzxsreHquuuPfVaixlDX0VmcoyfvGV" +
        "SmeyesJ5ivvHIw2OHnAVH7a7zM1oXXkyHgoBQfRk5UHdtcZsR+TZjuZSHFnflw8kvM8hxH2ArWu52gy9OIFHxnIhl3HyPmaTAwqX" +
        "GQHLKrHwaKnTJY95Ha0GskgwaPvrnxtuoXvAquPl0+/jQfSvAdRIo6ngEj59bPRinN2D7+iH4Rz8F+Vra4YOJ+gPSawtg+yvNqWR" +
        "Dc8ZFLMQM4fX9jWJOe2pEQfHmatTNbLvT6Fka3HFtRx8JfIdW6timELH0k8NBfzIh1KLVYqMi5+OLNiEjEnf+wDkFECiwAjdLHaa" +
        "Ks0qyXRjHNtlXPhUyCFKGBi3VNRf/4PgEYyChvVzwcKQlqwhjNZ/mcxUL5dCB/2y4BTqM+M+KfYlGb2/4CzNCABftLnFiJE3YIRa" +
        "CUNuoZw21NIVjL1y78ZTG5ygsPhMtk84DVMss/9kwLdqZjvJVdfWuqYTNyjQUpgVys1cVvxnoAeBTa5TcOkRJ2it/lvNo60wmCV3" +
        "BcrV2krm6hZoYRyPiI5uJRIkORkb5Sa6qZ5GcMi4Wo9vW2LEckD39RzGPpSxXvwaq9xvk2jvigrXayRL3PofPZSrbzXMgDciIvGf" +
        "gZuTFpW1J/AO9JdrHHN3lHm4XQHhupK5/FvrSyckZ57CQNBUBmms7uElPN6mNZnDGf//p/TWlBcoa2ziKviinQytH/ywbjkGvXXa" +
        "sMdMOgrx1ieF0+orp7QnN6FGhzBmru0Cq5WEkGHXf0DuLQR1peKM+p4QUP2WTU+dWbPv9bBNAhnT+f8iz78irW3XOid8OE+8uz7S" +
        "EnHEKn0TJasyb0pBc3ZAGMDCbflWWTDhJ7HojSunRT6nhHm9Z9qQX/x8RGUQUqok1nRTeJW/vvqBNneXwZROWkDQpsjqlrewDM3s" +
        "ejXql2Fc+59cGhfL/QPkNOFg5kF/THhT/HKhhA8MP76JC5fXEwcZBmrHN1xRJSOUVvJeMqDAn6Tvltra65mrAuTeMyO7YE3hIVIv" +
        "yJZ/HZzsRU4wEtsnpG0aSlI+c6ojkCse3dixrX8ijAxfwlkFb0bn3s0dZb3Loq/ptzPMNZQZY7fxGjmI+9xnHJ3m57s2E8rq4FSZ" +
        "Xna6hoB8w5Sl3s0iniNafckCwhoGoo3GFDYa26vVGcrQrppLKCnYNaeHycJTSnh2d11Ep4OeRCqYjeVB9Zvo18UUauHcwlQt5YzO" +
        "zDiz55FGPj2FVN8hqTFhlzYjKUwcHtyAlX+OW5Z2/0bMH8H0uGb6OIpl5n4TkpMrj98SagHsoABgmfmbC1oa6iG3OuyvLZ5Z5pjC" +
        "zbkOaeYc/aYnLbFPQtIrXBx6QfHukN29ZOv6H8RCgjFzh0vlh4Zbn437lk8/I1bQgMiukfL9ZFBeemgEo6ycbU8L2GnVzP12c2EO" +
        "ZC8U5XIGii2q4M4PYD5JGyc9khQcPigzJVl31ldAbaCIVLeKWvX6o0znAuZN3VprDRG3ejMN43UPQpcgxSA1AEEJey8gXO6zohcj" +
        "EQqyhUJMRtLlRpg9o9E8953oeq6CoGe/6jgnRb+EQIbKpuVpzEejpzcQrRYjTlIYAvcAxCKzNOJJUwe0hmMVjZ5JcUdHejrwkDhQ" +
        "Oo0FbBibF7GiDDRmHhfMl34MLpk/wh2BAxcj0TIRS7pmwDnrKuwoJTlEbG30sbjw9e3yaxa/L2LeEcBaT4vFSGgAGVy17mqu3dJk" +
        "KpB5gNGYym2/7lVyCoPDlcLJj2LARPrwziapktoszLLU6hkObgKLlQIZWE75XQ6Ay2BmB3BnCDTc4o58hsKf7D8qdm3+LM9ojase" +
        "YgvIaZdYnl5QlTEZRY4Ynl8+3Lx4LDj2tv+wsPuN3MLnGCEFVfZ/00YaiSim2f6tVOcK5Xem4FGScvuWyISXcKKhmD+gG5qbPVcs" +
        "2tieLdWb/oGBez8PqE+ozcZT7KoCHUc9s5/1Mg6awneI6w4rZZu5BClLhY/oQfbKulhF8JLqCouJ72Kfa5yfllGYG4EuxSZrLFRG" +
        "tPZDlA5y0Z512diOlg+ahv1ftAF/qtWRHH+2hwwpT7dSw3Qwez1bnNJW8plD6SKHnY5dQNpyt2BRz7nn+YDPeU/BBFKdARIp4cTw" +
        "f3S8ReKto4Bs7fVYXYRbom3c1VuCL4uwDBNO5NNRTJIWEGZnDjCPAJBQ/xOigjFAiQeJBjimklGodyn4Sxnh36RjDpzQF//Rq2dJ" +
        "YaqhEDo2q4iwrXaCOHoLARV3j4ZX/o3tweNoQktrpbXYIgam5UN9TiosQdlDdRSp//ijEdH9//YO2ahGRt/21kY/ZlkqBgGGcFuI" +
        "BlrxRbgBD0esH4O3ZWEqEOIRi/MMxz+hXLU4KjPAC0tTSIDpuglpear21QihsCSGpXebIC31cKSDS1lGc7GDEnY+pdzw0svCTJbD" +
        "hDisE4drVRteDpi6RpESZ/j0MimdEx6v6NtjS46nGq4ibYaVn1Lt9yB7RTDZWKuqstJQJ3kU/CqRzPRe9znDGbmXoyFV/xrCMguC" +
        "t84DIAPB6w6D16PTWeFQBzQwyw90eVVtjmI/7q16s/33HlBm770xoOwCagC0iQpDOmXjqMdpWcxC+A2HsJjbRKsx5vAHPxMz1GRT" +
        "C/y3R+jsfnW+0GnR7KGc+Nlfa+Q8r3gk2e+ys6SyW60JkSCx1u7oe7up6+zu/5+R5rMY6Z2ceyoibOGm0WzloBN+vk3eHMTF0Me0" +
        "RXJfCLoGWlUDJtV1Biq2tvBnPlF5zpmafdBVrBQykUbLstkgOkhITKRC3y4qOmtQZka5Da0wsvnBNfNxZgPrECXkm/20QNYZpYAg" +
        "OJ5m3t2CkYE5tz2JpyvcCf9PTAG7tpVvNq9kQSTDg+KUPfifNS9LHgJuIcjPzfo25QI/ykPfBsnsIHGcW4S57ppJqCOg+OpkYAtq" +
        "5usNr8nEeoRvGFxFsrmggsLz1xK0yQujTHXwkU4dm3AbgQLGU+qYy0j2vpLMmTGFoT+a9CHQab/kPNHOlHW1ltTSfKGEg9cQiAvX" +
        "7ZCAWH2PG4Yc6zHnEDgkF33OSVX/eYPJmrnzXmRhcQRGIEJIGKzLhYp7eR904MjRfNjOCnJDRbU6mswR4YMzEJzHLAb60x6m+phq" +
        "8CGEKWJFRKmKw+2boK3QYFTSumZhdgfpAZmMZBd/lGf7g2VmXd/JY8HkwQgm9/FcLA2/TXbtfobLGy6Fs8xGzY8x0Myx4aLM12Ao" +
        "TAuvNjmDBwok9YBmwntuYFjPDO4w8aEXnpAyGe8b8LrcRSBYa2sNcB3ZSB15/zHh/C80VvEUQcHJgAGLtZ3ylIzuFdNtfDzgGvc2" +
        "/zRXtR7J97YwnBMfcC51V5744wsMozkv5U7FOM3G9vshsp7EHWtlf3WmLomYfhyjWn/Whp2DXJFPPwl12+t7A0siS0zOD8HGeVOX" +
        "Kbuytn7mT6+yhRzcuL0AgkbW14xfA15CF3svohxMz8GEY//HknyDR2bnmP1lzA4U0Y4mVEty+AAxGyxg1JgipwvVQA6Bgr5beR6R" +
        "Iy7N62UXk6dlzaNKs4sOSm1jV8xt8TqF+n5mQP8h4RCilOu9/y/oeZoAB6U0Pl3E/7HXbkKlV8fiVtKz8O44ZVY6SBipHEPf2O+a" +
        "goz18sucdPnMDXVTNpif2nX7XIYDatpv4q0aZTHq8x2cgoW37heqtFfHV7uRvOShARp5a0S4vp1Hh+BUyAqzB5KttXfGACBgaFwi" +
        "0JLEp3jLB5Dx01WFUuAVTVMPPy3VL6Z3azxgIeh13lxspIufr6MdL36nnOJvvxlmZdoWpHUd/gFSCFeWfs3a1aWTTpkatCmdX3pk" +
        "CNza0P2Iyi2h0q4fDjLXY1lmUlF0/r2tWjBziPMwaBKCKHhA5MDPp5YPxQ8ue1WPoEGLbuScmWB3a/gUsofjT1VOXNkU676N323l" +
        "g+5eEbnjmCTwOhuZbpiDJFo/anoiqkeSpRzdUFuR+q/eWD4/Kz0ps8Hoxy/wLezzWRofaWPbkrM6vKhNmD3mDw6MHlk3r4ZI6S+v" +
        "kU7AjJyCttIQGhkfTW1Vs5jRgvwPRsi5SWiKp4leWvS+xDeAOVr4/fQ5PQXyLjz9VEMRIuP8o2AjJXjP4oj2ZI79k9Hv1nGDevMu" +
        "UpDnbhNiOml3wzveo+Txo1DA/UA09q1Ib8U4HeGghfyOpGdh5pg52+oQB/s5kSHMO5SFcdmxP/4+CMk6bKcDLKI1pTrBikpgStpF" +
        "51FwdEyAsGyewphCuUCh+p4u66TwOhrslVybA4ATWOokdIXxfFUygPZTdmXhk5HUeOHuXBgeZuJ2rMO6JCYD38FKKjfbnQrxt2hh" +
        "Rp4oVtzGc+5xTxIwxuupmfwyDpXqMFOm+I86OqJkhJx4FrJrN1oe7KVhecqT2NSxrifQv0dABWNriOW6ziLPECLs5AmQZvAC8Jwr" +
        "418wxy/rClg6EUqiitgXzRVRfoHb2IC9p2ugLDtGqBhFekRp0njUrvvY8ko7+I+KteoqmZAt1mZ/pIVUOmsKgY9dZqerIIh+aXpQ" +
        "FyAQWA69GmvkdPpTnnGBFkmY88hlhWubvUR7vK8AJAB6h+IZknmK/h6QGiN3I01zDZi4I4F8zBA5SCAMsoHflxIWrp6xbCkA0yX2" +
        "rkFKYIQbZxFYQOfrJh6pvSLI+hHFEVDd1Ow+NVb+rHLx+FLPQPuemPX9ndxhAxvjSSj5s7zLR0+LxNzIbH1/rJoTz1hwDQlb6oOA" +
        "weR03g4HWRp3DMO5B1epPjOtemws3HlGYe+kJ446qZyfBwm1Aj2f5xKQueEjWACHQUbuWV3yx1bkEb5ez8ImrZynvk8/nfhOdtt8" +
        "iTHrcJo7159bcHmhGTRKrxeJSoUS4bFBv4+VaVcgnSt5Y3VCGY9w367ORD9v4aE="],
      [160000, false,
        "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"],
      [80000, false,
        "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"],
      [40000, false,
        "AAAD0AGeYXRC3/AhxCP574vf+4vzFxK+L7juWlxic9Hl0/+gxSercz8VyfCRi75/3jLVh/phz37p8WAPbWCL6HBF8xWVJOrI01Uv" +
        "NwK6V7lgjaus0wshjMcDua78EdNnrnDLGv1sNM7O+y5c935cMcST40w1sZz3cBd/W0cGfnlyAzVUhweDTb89oOioFk17OQEvU07r" +
        "+LfNmzel497mr7xU5IQu+WIHSmNpN3j041zUeO1hsaqOH0jB6BrJmEKj+waB1ozFJ9UU5g9j5HXPiAk4cvJv8yvZg/nYJDkM0j2s" +
        "5VDa6GDTMYYVQODziqiLUVIx4EeDvZgaayYGPsEtdyg+086VdRlUToeSktQwRtBVV3h8fjPi83/XOn8KabTPaBA0HVU4FGtLGFri" +
        "I2SrRZBDGua57Mpc5MOhf0YY4nwln7NXLYb6ZX3Dtqcknc3AXxtNBB3wCdnu0JiXYXfwrGGq752YLCC/ApDcEURA+tczn5zHUcMj" +
        "PxmhvQwTjNJNvDmSHkkEo7LP6sO+dkdWA6l9Nmm3//OQw06Eb9nxmS+hxVomSc3cxBKpm/PCcV34rxULCUIXNM2YfHsely9zcEda" +
        "BOBgoxwRXDsZTi30cCXYSbQw9q7C91J2iMbmVlFYyXUl9xhAMBI4EuPr/+27RwYS5Lteydl6y/Bu51MAud+ChXRinvBqKUQJjdTu" +
        "UJ26L5aW3/oVvxRjeJ35OcBmCzirPjxvIbNGKUzQD+iNIEMiJLrr6njdsJT9JT/2D0wU84ww0RT1k1aRuZHpgGiE3xa/dzfICHoG" +
        "vRXU1oy97CV2Z7sRbHwaf9VHK/8/48wjySTkP+/lbZ/EeTCY4cFraUMST5BPhIyG7CimzcCVcJRCJocgCEzMgBUddVIqknI39F9A" +
        "ldKNbzrXe10WwIzQMeswETH7FRgiBjFUl4hGhh3S+jUqkhZSRs6jKPPnV2rMjwYjSjd3roBLMJ/4AnzoM1SABqalldg6hY0xUcIk" +
        "K7pQFdesjIjqyA0k5fPe1Slov7Go1n7SUlXIGEmaoEd8FGGGHu60K+ia+TKYfUpIHd1neyIQeTgWHr+RQw1ZW2O89LuOgh9YVM+6" +
        "WUJ6Q2KvDT/fjCaMxoOyZeOO3FilPC9JTU97O6cpgfvf903K5yvdpfbRsQZPOx/f8iT1FHd3TRY5EKnfeEI5B9q3z4atlqO5wrQX" +
        "JuyQq2alCPXzAI6TY7lRWNjptCFtEU4n6fNcvE8Oi9DtSlsB0UvkzTmHVSUh9XshWYqqTkG6AZiKZP18AU8VrzC0KLkNWKdTC+sJ" +
        "QyS4oow="],
      [120000, false,
        "AAAD2wGeY2pC37a1Pp6qh79P//kOEz8bzbzhsLbnj6113vh6WaJPKT3BrpFi6GfkHmu9vF48GpBPWvWzTPowxaK7MV4bWRYFJzSR" +
        "BsurQhzVxBxVpj6uS1Ews1PaPEA1/qaxpM16if/3amwWEfazn8jUhO4OJEO8/l4JZZFXb8Bj1wIKoWNHqdX191SPmasY1vkdR6jt" +
        "2KNg7lDFlTCUzZm0Mxl4lUGLWjQK4od8Bohe/kJ8Sg3qQu8JtzRCwu28xyq7Nxsk1oGqD9gYgSkaSaWi8a1s+/ytyF2z/PNHDojd" +
        "QXxr2q9nqKR6k2Wm+NL+zzkOopd4Hu2l5Q+92Y4rSexiR8B+ALLO3MxNRs6avzebfGg7FaU6GLzzsg21h6tk/lQihSRjj01kaR8D" +
        "QQx0tJMi7BD8tFSw12Ar3+Py63MM5OLz5+81d62jE5S+9lbh3Vqaw9cP9ieCl3rmV6WkP2mqB/iFOtqC93ujFtPYei0vvivOJMWf" +
        "PsCJ02OBPWA8H5n32StcXHA8m5PkzbC37kTMD8WIeSFvF0YLd0ANy6tmq55n08ngmMjI3+sN0mVmjsc0zJljMlzRmdhNiRE56o8u" +
        "OBnI3C877aRawZiI4VQneY7OLFsMvn9P/oZ/owM5P2idsX8ezaprCL54gvZj25iEkE6SefXNp0OSzCbv5oHuE2yEm33z7hXkKTJ9" +
        "sc6DsNrzXWt2b9RDOZ8P/pVbU7q5AjxDldAq9EpOK+R/3KgXqpGhT8baI8IFsJ4xIQl5wgjv2z3jF8qnSApBWRntC+c+Gznnlypc" +
        "K8rtF6i1HAYKr9oQP822efg//bIrENzWy2K7i4JBzpV6K7uNXJulw5QJuOsQl/F8zjpv2dr8Rf8iYrpmWr/6jGRhKsAjvoQ6mMPA" +
        "Yp/uU5z6VpI5SqUlPx/gCo/Zc8Id0pZ2+NNTXZ7EeRRjJ1TF2ly+s1Jez2B/2UxETz2LrZ/z0Qu2qY9+UJ6NN8ah7F2ZJyWv7pGY" +
        "EkBLdPWGcaQDtvd12XwxPWfswog0kU9D3emNVvhIufn8tNRSMXCUYBrTgsXMiLORGK5+9DOsMuYHnf5GiXho0IxrAj4/VetgIOmg" +
        "P/XbtZcxsdiQklKA8UzPpq3hzlvkmSQbGqkRcwa8Ki691Nr5qOUZjjy5ufzcQvdV3WXXeNQfIPeLfScGo1Ax89blp6SJGEE/ztH8" +
        "7l06zgHqxhMANDwKioqPMJpUrw7E0Fq+RlpRtQij/MZ35OvLv85ZvBBe3O3pDlS9h4DC7J85XbnDur0SLAobz1FnQwiTyUvA0gSM" +
        "O9LKILmq9SpfSKqM8FCzgQ=="],
      [240000, false,
        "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" +
        "5XXZhDqHKmc="],
      [200000, false,
        "AAADzwGehWpC37a0rsGCCen/jHLZUQOtPjNC15fo/HWgQqHDzjC3wICdgJI4GwPxt2brHCooq6m9TSVgN4OGl7v/l4eUQa3yulvW" +
        "slBA8Skar7VLWg7cpUfqHHcWMAFfi6KWoDLn/1RwqEC58Aiw77Z3JT79tfAh3KZwWD4FNsPDATS2cv/Ev8dhr44bT4MHz+icUKkn" +
        "EiqkbrK+JeDOmtDYYa0y8Y1Q3AkcfdlKa3Hk3OYZjKAsK2JtZqykYUKC1scDe+XfRD//YbOCriA8XHIrt6hbg5SmoM3kbYYzthMR" +
        "3XYBsuveQBgKLSZR+KvkokugZ6j8ifkk7RRr242CMJ4PJjA6s1TWVi3jDlLDaTFoTzrJCFur/QzejItWvIg1gNXHffDl6wopUpeR" +
        "RuH7Ox03WaWJcFeKkm5q0NWXbOcMAHpoRd7BcDhiq5CphpErAYBva3zVh+zec1ioUtW5f6GhFZunjAbhP/QA6J7j6xBLuzpKUi39" +
        "3aagDogjLjvV2+QHOrwQ9vdcohUEC6nKv4T1H8kC8Iq6mVgjnKJ7JH6rPelvopNLwineN9u0rnR6ytGNvtiF2d9H1FnVLnMahz4J" +
        "MUu243vFYfLDQf1EAiil3gRsnjCFyyJj3Vl3GdM/aQOMiyWJ/Za39/My7hU9E0uhM0Ik/J89gBgctUhh0tnXqZ6yGJjg4xaffan6" +
        "Sob1dfpmHsmWgIicGhDvl7ECeUbDnIf4Gc6XuS5c+ndid1rHnUEfjJponE6qGPZkXfY3X/L3X7Ai9pCg5YZ5xO4UxNyLdsyLgp3Z" +
        "rEOpQcsNqlEi/c5e53ZRU1U0iA8kAFDyUTo/wZOqxiMvoZ8ZKg4bD5gzm0WYzUIhbQL1QSpKjWlzUqdqYFv3htKweRMtV5xxJdPa" +
        "sTwygXCronF45RjgEnfhb078Y0fPuje4/FNCnTcMUAAGe9srJBCxnTuu7GaUFs09gNwKS+zD6l4PHnivynFmrSS2QhPZrTT06XrO" +
        "NnBKS/PKKHvW1YUhGrsFye4MGdruG1uRtEPDz3wQWSKWVSLyhrQYIhZ0a4wHYllIw+n/C8MGKmyHvd9adqnXc8xn1jLXXCQuMpKE" +
        "hTjf3q3aEBAsEWIJKgT8vKJOzyYeo8stu9WX3ZiQ+U6abjs8cCrK9gGIlzqs3xitGZ5sDk3nHtxKpVJJ6LpcAYfA+HvkttmPlXzM" +
        "vlM/lfK7dOI1aiA9GCya79IIdEvxbMr4BuJA1otmQ8pkeQW5HqWT8iUrZLEqVDkLeshADbmJLKO+BjeJF96BN+75Zjfl1KBjngI7" +
        "f9VyyQ=="],
    ],
  },
  {
    label: "high",
    codec: "avc1.64000D",
    avcC:
      "AWQADf/hABlnZAANrNlBQfsBEAAAAwAQAAADAyDxQplgAQAHaOk48swAsP34+AA=",
    packets: [
      [0, true,
        "AAACtQYF//+x3EXpvebZSLeWLNgg2SPu73gyNjQgLSBjb3JlIDE2NSByMzIyMiBiMzU2MDVhIC0gSC4yNjQvTVBFRy00IEFWQyBj" +
        "b2RlYyAtIENvcHlsZWZ0IDIwMDMtMjAyNSAtIGh0dHA6Ly93d3cudmlkZW9sYW4ub3JnL3gyNjQuaHRtbCAtIG9wdGlvbnM6IGNh" +
        "YmFjPTEgcmVmPTQgZGVibG9jaz0xOjA6MCBhbmFseXNlPTB4MzoweDExMyBtZT1oZXggc3VibWU9NyBwc3k9MSBwc3lfcmQ9MS4w" +
        "MDowLjAwIG1peGVkX3JlZj0xIG1lX3JhbmdlPTE2IGNocm9tYV9tZT0xIHRyZWxsaXM9MSA4eDhkY3Q9MSBjcW09MSBkZWFkem9u" +
        "ZT0yMSwxMSBmYXN0X3Bza2lwPTEgY2hyb21hX3FwX29mZnNldD0tMiB0aHJlYWRzPTcgbG9va2FoZWFkX3RocmVhZHM9MSBzbGlj" +
        "ZWRfdGhyZWFkcz0wIHNsaWNlcz0yIG5yPTAgZGVjaW1hdGU9MSBpbnRlcmxhY2VkPTAgYmx1cmF5X2NvbXBhdD0wIGNvbnN0cmFp" +
        "bmVkX2ludHJhPTAgYmZyYW1lcz0yIGJfcHlyYW1pZD0yIGJfYWRhcHQ9MSBiX2JpYXM9MCBkaXJlY3Q9MSB3ZWlnaHRiPTEgb3Bl" +
        "bl9nb3A9MCB3ZWlnaHRwPTIga2V5aW50PTMwIGtleWludF9taW49MyBzY2VuZWN1dD00MCBpbnRyYV9yZWZyZXNoPTAgcmNfbG9v" +
        "a2FoZWFkPTMwIHJjPWNyZiBtYnRyZWU9MSBjcmY9MjMuMCBxY29tcD0wLjYwIHFwbWluPTMgcXBtYXg9NjkgcXBzdGVwPTQgaXBf" +
        "cmF0aW89MS40MCBhcT0xOjEuMDAAgAAACipliIQAZ8z/notJOzvpG7ZwoxtKAcIFDMEt1mqS3kQxHBJJzCQtSLLnZls7ui0gJlg0" +
        "hxZW5igIsmevP0sxrnlD7acFSmSSF44MPAoF/Z8DgMMeBc9Ty+hQmWdDtFu4z2JxiKRZzG//3pVRoP9uLA7LvCj6/ge8DNWqWeAG" +
        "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"],
      [120000, false,
        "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"],
      [40000, false,
        "AAABtkGeQXiEv/yHM7U0GJC/1pMc2nc/qc1t3t/I3AU8Gklh9O+PrSmPev/6zwJM7bZORPsPS7MmFCYi+613UaLyUgkmwCbjmLs0" +
        "QJX/umnBOLdqvYGcMlvI1wWSN2IQZk4fExhhg6VTKeFhis19Mbn2E/rqf/e16jl2l/2LB0JkOhEkyotCncPR9uwf3pMuQ7cK77tR" +
        "2m3rICS4zPoSD+QG5VXOhrTV4pAq7n+71o1N6j4ZKfcr/Whf1sR3UxQfCMy3uIupGomjvmkqakOss0ejgXPxttEYQZfV7+YDx8hF" +
        "sQGLobBwYKk5smLHJIYk/Xk3ItLRyzeNqVwTkhJnMecmTVL2NYwqi5T2yrMrS/kBW4NbV2iVYZYwzjqROhyR70tzqDBYR40rbIT2" +
        "jHo0FjuT0PxEtuMdmZBxPZAI+d89WuGtcjPNZSrSMMM+Xy04V+lVX+R5ZHuNxXiezFiy0l4p5oZ1j5cV0ffJC9Nm0yrG2XRabFTZ" +
        "t2TFhlDVnBUdMN1to9YXToNw5vQpiln5srsZ+tDdzBBER9EXNqRc/W004ZyGRkDbJoFmXdPfW35qK+VK33xeVii07wAAAh9BAUJ5" +
        "BeIV/w1quK87MrvZRYln7QAaQP6uEVegfLQ/QBRXCqfNgOX/Jv10++5/rtMjmunUNjR94KW9pX/9OoMWFffQWVxWu83J3zFxAuUs" +
        "V2w0qduE962bmOSb3X0rFar4tvajgMo/TLpeLhLeEjM2EyZHkUU3jaF66DIJDLgOQGoDx/e4FSu0UBXiXsQyTnx5pWDAtO/O1qed" +
        "jaNdGyyNgy2vsFYond7atIdKFlub4VJcFutgsq6JPfXYG2rpZn7oi3NUnQzRMPIoZY5XI8yXzfQwhCW5oyDL1vPpQro45mmPjqP4" +
        "lpzwzdkD6pRbnQZkkHUnNP6L/GTYB2YJZur8S6AiKtqkQy92vqkywoWCtu11o/siQhUxZtIB3O1o0XwGothosrtQRsAROKrZaFrY" +
        "gLqzFqgDns0UVXtjTqmuRe/mn66VwSiPT4ksSTinxHkeGohsa40s6x0cNt+dc1mV9SioTfJVeKV7kVHsebY4bkCZnii04rgJ19+I" +
        "Hp8CRZfsWf0a8udoES8UqisbctF+rJIe7nrGgylSA6u3kJB++sWuTqVMvWSic3/f6Lvzk8IU5V4GP4QUdRazJ4hdLgjcUxMp/lJw" +
        "fIDvEEjq8YvbfMfR/vhWctOqqHVLt9fxoSj+4zZ0Ru42uIHTtJelkJh3eQuhvE99bw2MVLsxwlqUU5Su5qh6FQ7ViMORh5NXu0TR" +
        "G1/1CYy7FJF+hUjiUoc="],
      [80000, false,
        "AAAA/QGeYmpC39/TUIv+ekO4/81bL7KQxVZTa+P9+h7cpnLEks/f5Z9YK9Gzu7KKVrViWbkThTMsAxl2GYFSqADI4eXUzRnSr9Wf" +
        "V/C0SKCZYhmbO3v7xIEHTAx/QIyHGN+q5iULB5axELBXCgmsGQCfH9nJhUKK+O/tmZ/lDIZohY5ODJkcUG66Ywh/VNSodkHG+AeO" +
        "FnpdkiLLjS611eYjECG5dq8L49mO44KBYJaRWQEYYVPIrj9xdckuwhv33GVl4kT2CfTqU6d7eHWt/EN9KNdArOpUrJvi7MAUU+IZ" +
        "TGSeCRy5cW60YESY/YLgq5Et4ic7Xve/OtRwZ9uCr4AAAAITAQFCeYmpCv8L/YLDA+CZ+YaIAIXFwvaTLrouRCDruZ5J0XWmeS9I" +
        "CsA2KGrVNGM9AHb6s6WB15MVLSTibs5kiHGx8NM3nhf/GBFCpqi/E5YuPDWdGYLwYnoIOioB4VmTw+SzXZOET3Mhn6x/QYTL7YJf" +
        "XVofLkn54Nl50neOn07zmCtcpXMpF8hiLR8UOAKcfTwfCKqemeS2sguDyMQsTnEQP0DbfbtqMV1OyGrWoCwfQlYbklRuD0/ZI7GI" +
        "F07DXWMO0ZU7LQD//0NZfRKhS7+mF2+jnnS2D/SFdkcBvx5k3yj8ICDJx3AoSt5hy1fmmrYxrhfdQNaOFyYX/DoTt/wAEUWLxhTe" +
        "I7S0upJHY80HKAHEXqVQB7TNghuQCrQ8XYWfpMBes2V1NW781K23yS+McNyLFODOa9uu80QdTqkdDovfk2sCRqKM+TkEVOwyH2Eq" +
        "ErS7+DZN5G47ZEIXikfXeLjMHxWFelva9xuJbNuPgfN9QaKU/a9/xvFmJn1xxjbGCQ6Jj9lKKxFMxeyb5OU8cSWAvvwJU95158pZ" +
        "fRfsCaDHAXobT3RU1pU1txOwfiszYissx7aW3ZqCMQzI6jkd6hlv7LbCyVwb9FUMLJsnyOShipej+QjtjTrilbyWl3fmy7Onc1Wp" +
        "FWuIXH+nHtahzA4y7IRZUdVl+DvNzGxerZehcliQkpIK4ySzd0F6b9pA"],
      [200000, false,
        "AAACnEGaZTUILRMpgp4W/9N+K9oU5hbHfW0+G4w+eTvFEQbheeyq7T2Z4v/djWCB+fiB/8WxPLe9iLM2Z2ucFOgb4+MRKrf66tXj" +
        "0N1WDeqXyjO8JQJKvyKNpH/RwQivNCwRGICKaf///qCsNVwcrIszsJX6iohaUQmk2tJvrVlNOFsSTrubHuMhcyRg2gN78ZwW3mug" +
        "NSAzxExKJwazL376TQMqtdYB4ZIMlc6XVx/SCeytcsrrVkeSeOqOdzzZHpwl4RaAStlhd6IuX0Eg5ZKtv4YN8dSmoTf/Ehr+lvX8" +
        "FcoB0Mgm9uZuocGq7yQOt+XWOecrYF92xGIZJcSKyv1gZlvSa7wdEnd+Y9BkYlVDiIm/FnrgGSwst3+wMBTTdGbhY/FYU1gr5Hb3" +
        "V4CzlJjdXs9ZP1i7G/VrU2UioeN3Ndq2sTqRvutidsTurU5MJVV4yvVQm7td4gVe89aVEP2PZRGrZdUVmfHqCxn7LUZKxYNQzNna" +
        "Q3wbxmCUqdnUWSUWJVcT2jdZwd/MJeLMoN8UWkoTnH/7oLuSB3ffk0cTR95+SRyecBo5ADwskCRL4J/+yu61UPCLurrrT2MQ7+ct" +
        "Xwo4uPzEhDjqWYUMMjHvqywTRGo9fOqwVF0LJMb5gtgl1OCYVOjvbH6cNYSH4rk4oTUw3Z4P7JliwYD54UCTw2MwYWvxMlK+BoIR" +
        "wvnRZdQJre4pQInaPikHedIXtoW4yTsXuXnsM9O3tSWrMLLggXcBe6+XV4ycyF78oPK96UvqbCkGSz/ghW1tho/YMqKPr01yP6i6" +
        "VCEpqIp4Z4n+0m3RsoGgqeWMXcLpBteSc3BLErVxUmDZe6QUDrsQJhcc578QRhjZGoPDkf8+Qn4z32DySiLRQRnAy+7OmPXhAAAC" +
        "QEEBQmmU1CC0TKYKeFf//jin324liq0jjlbfO3tdpXtvf6u6N+pTZKhACSBHioE9AyC0OpM337tOELzvzgy/Qmi1pAnqRPx8T/W/" +
        "LvorpYyN/2XzdV39WKU8nGfX+cjEjxaEsaKxOFBlAh7T3Iaa95LYYgyVkZw21dZvMdvgqD9Fp6gjIEnZ4JodbNboc8AgZ/NkLgUj" +
        "rRfU3VrZ5R0A53Q1180nHgDOv/07az3Od70cSUgUsaIWvfSya7V4ejTwTeN9roWpd51uuthCa9oE8fg6vm77nD46FBfrD/IY2btv" +
        "ZcagZIkGNNSbtPvXwROGTRai0E7ognyvuf6gqRFBKyR0fYjy0mcQ9JpQRHQx0Nox1Kxhux++IKNjF2zcCXnVsuMZn7Lb8zpvNOW2" +
        "TSLD2iurGkoQYzt8ilSpBsQBEn+CWTvpLbdw8MHGjiY4uSKaMJJa4pLKV47mzBaaO4SL+Bdp8vSulraue1LEg6sWoAkkoPVjLHIA" +
        "aKDnoL3oeI3IaY6vYl45akK1+pwmwqd+xXCLBhWc1OU4AO0n9whuXRmuXi6PzmtF9+3es9tVzuh5Pxy02huyX7ZcCnkSYnW8gfrW" +
        "ytG6uXEp+Dxqy7wXar1IKE2LcP0hplVX2gj7WlD1mkVTQpx5/zGGhnQOLSCWIOR/f9UzaXt4YnDaW5s2jKFXjtpZfspn+e/yAKgl" +
        "LTIzG65lEacWHCxjXpdojWyLbpqCcLW1uPZP/m3w2ghdaDl811UXhnN+eJUIylvI/N8FEQ=="],
      [160000, false,
        "AAABYQGehGpC3/Dqx8SNUtiLEevSrDRuhrr6ZfN/Shsxb0XfK9UNboenoDmjgPEAMhp2AJK7L/9eExhpH4U/mwkjtuUiCeJxDTmw" +
        "kpKOPV5LNgRt7XiH/bADDn+iy6Yh91txlIRmU0HLwzv/zFxYnAPAe78M2Un5DigfQbHIGQzC4AFiPcMUfbZn+f3iELQELHZkCmSB" +
        "II2wQGS7FMkMHxkJE+eT+/UG2srisfDpNfh8yXeHEhXuas13hVTFAJ6p9eHCkA66vAkzbSgQzt0yNcTem3QNl8bmNIKESAyOsbx3" +
        "fezr00SrOd1H8YWeCLdHFoYERj3ViAQYHTv3+bcJlExDFyxkUaukAJL0wZlUmkpJfwON02SjxgOuoe3ITnHn6wd1NbmhhRXHAx+p" +
        "yY4Qx6Oir6JEMQ0w9M5CzqsFhGvibMiBcPT+DvvyIcWdmzkvVzLdrRrGuNqyK7/JdvboX611rR7JAAACSAEBQnoRqQr/DXUvxATp" +
        "rjbRr+Jw+2X7EJRHzkI8kgZKSgSQvsi16NQbnf6STv/iR6D9Uy9pZYofheUXxFboLIezKY/LMVyyK23NZfgLkBtXXCWx2RQy380n" +
        "DapwNhoc45FrqdiuWP2IfQiwdITG/V+EWCQkIWW1HbkXkGVujXSQhzUNC0qkKAYJZ2UVwCkTAnOKcQ7mxPSzzLOdW8vgYMq7mQ06" +
        "pLjni8N6LCIlIibS5wEgL7Y4/xSO1o7z/jp17FRHDIwBTdWdClrB5NL6zYG1/+K1+dLnCrrikNUUhuxcnYwZf/JuLfEEgJBy/S+R" +
        "pMmYmnjeHk+g3Mhht12hnGHc4qDYjlbF4cqUWN/ngdQtfJKwBzpEcbHd9ehwumPJGOPLDLPPT9HHJseqU8OzLvSQsTyiqs83iGh+" +
        "g07iIEB3GDUZI4tMZMQmSgR2XeV8BFXUhzdCfDomxjg8YYIiWktg/P4sS/iOfBR4FFjmO6uvFoyzBYtxQ4tYM3LSHviaIHdviDE1" +
        "0BMnsTs0/DyNNdtcLcT6zqbf//luQBvibfvWiiFRuzVFlWhADrCQwP1DrmPVHj5NRVj8RefB9/oCgiS+Mleeg8CHfKHz8O8RG9Gg" +
        "uw8RDkxvQta4g9uuLG2sbJs87K1O/7abQ6HWqFtFjjfqp8MaGygffPxxzL/RylqX2UobKPRW0JCDZTpHCVQUDG+Cy6kjGLsWRw46" +
        "hvHHtnbM0xRj1JonCE6eOMaxBEke0Kqb0iYfSNm2s5siAl3Oo6QCU4KNtFjB"],
    ],
  },
  {
    label: "crop",
    codec: "avc1.64000D",
    avcC:
      "AWQADP/hABxnZAAMrNlBQZ+fDmoKDAyAAAADAIAAABkHihTLAQAGaOvjyyLA/fj4AA==",
    packets: [
      [0, true,
        "AAACrAYF//+o3EXpvebZSLeWLNgg2SPu73gyNjQgLSBjb3JlIDE2NSByMzIyMiBiMzU2MDVhIC0gSC4yNjQvTVBFRy00IEFWQyBj" +
        "b2RlYyAtIENvcHlsZWZ0IDIwMDMtMjAyNSAtIGh0dHA6Ly93d3cudmlkZW9sYW4ub3JnL3gyNjQuaHRtbCAtIG9wdGlvbnM6IGNh" +
        "YmFjPTEgcmVmPTMgZGVibG9jaz0xOjA6MCBhbmFseXNlPTB4MzoweDExMyBtZT1oZXggc3VibWU9NyBwc3k9MSBwc3lfcmQ9MS4w" +
        "MDowLjAwIG1peGVkX3JlZj0xIG1lX3JhbmdlPTE2IGNocm9tYV9tZT0xIHRyZWxsaXM9MSA4eDhkY3Q9MSBjcW09MCBkZWFkem9u" +
        "ZT0yMSwxMSBmYXN0X3Bza2lwPTEgY2hyb21hX3FwX29mZnNldD0tMiB0aHJlYWRzPTYgbG9va2FoZWFkX3RocmVhZHM9MSBzbGlj" +
        "ZWRfdGhyZWFkcz0wIG5yPTAgZGVjaW1hdGU9MSBpbnRlcmxhY2VkPTAgYmx1cmF5X2NvbXBhdD0wIGNvbnN0cmFpbmVkX2ludHJh" +
        "PTAgYmZyYW1lcz0zIGJfcHlyYW1pZD0yIGJfYWRhcHQ9MSBiX2JpYXM9MCBkaXJlY3Q9MSB3ZWlnaHRiPTEgb3Blbl9nb3A9MCB3" +
        "ZWlnaHRwPTIga2V5aW50PTMwIGtleWludF9taW49MyBzY2VuZWN1dD00MCBpbnRyYV9yZWZyZXNoPTAgcmNfbG9va2FoZWFkPTMw" +
        "IHJjPWNyZiBtYnRyZWU9MSBjcmY9MjMuMCBxY29tcD0wLjYwIHFwbWluPTAgcXBtYXg9NjkgcXBzdGVwPTQgaXBfcmF0aW89MS40" +
        "MCBhcT0xOjEuMDAAgAAADSZliIQAd9Ks/dCb2dC/gFMK4qOZfWqjByqqFu667/K+nXUCh6D+IMvHnlqRi9DhzwSgYp8b6Cx3CBtl" +
        "CtUEvFdp5rn6qENIWFQX7/dzTnYG5xbzqzRt8KsNnlvkfH2F3o4MaoMarXcGuqdNPKLGGNTB3qLINFFza94ggNPJvHDcnrnSTAro" +
        "px1aE6/i+IGcmytZBZeZqy7zHOqXN5rGzCRjMJJSE3O0+fhe55tTxr0815roeyjHtyPfEnKl7kkmxJ/PMmyiztSMpK7YizcvtdpV" +
        "PMUxI8OfTXJ/75hKRz8Qv8HTj1GUJad0Wb1TVNmYoJ+gfPNuSUiEsD+j1OGL2KVydbJxa+lsZWnQtr3HNT2Lz1g/x5iIJzpQWO8X" +
        "4hL6WtqtsExtylK0nIsep93yv9ej8iFSJIJFOLPitMd/Ml+RkhBUjy4UyxkH2jNk6KEcGGYHuS//sLMXze7mCq+p7cxSYYhpPvef" +
        "HncFGuZMTm2MQ3vKmJWqxuPEWbui292bLZ+SL7bIcNyT9R26qzWNvvvD6mTrs2JA2i19k1LPc9xt+CNfQFLjI+IQQsiNZDACAkse" +
        "RriW8yRI0rNOzlBmhcNRMRxKzoK5AsVvgelwY5bA3pNqihgT0EFCSvPT0IBQ9hzUjZrViCTKVwQ44cMW76aBv73pueYEqOXPi8+C" +
        "axIYXGm/vMt2X3KVP7B2YOQ5e04PaaOmcmP0bloRkdnfIQRxwJ8+SUt+VGlnZk8jUVaqR3moYzfrzruxXOND05AXgrzm6KpdYSC+" +
        "a7oqZ2+bXR2hrpiMy0zUeE3CUi86WpJAiv9nCe5bHTjKYgXtPfGP/FWZj62iftK39lbvhc5KjkniEvEFcb0RQ2Tpk478YHL0GWeh" +
        "3Zhvh4expzTta2zSgDGB32ejY450OLtyKdWJR9CzFoLpq+4Se/XSU4U5oDe9aCIy7TTL2X/9RLPRIdYm6R75kpzbUEy5satnN0Ah" +
        "Ze9XGfx3aq+MzACygGPMdsBp33nvNcpbpY+0VS7NHOOa0ZBqo198CX/HO/ew5cfCBnfZlARfMeDkpaXolSpR1/I/31FuQ0g1UF1B" +
        "DH1qgH2ZWQT+g3HsZ4YszqJ0JFdiUMLHO17Wk3Sm94E5NfedG2w/MTSkfrJUYlsuGENzfiYnPxpGz/DJpQz1R6GqiaQuxXd/xOFM" +
        "NIJMyQp0EWFVLm3EPzo0lbHASbcklJC0RMzzdPUUb5nio3re9bScAs4QZqrjk0MdUij1pssKawf4+Yd0U4bnfQRlNb2+W9wep2Bi" +
        "pBu51AhSsN7ZmKNjCsGNFhTStH47LsHg1yNGQ9dAKi4rpDiHyG2yQHiV3qlZ8ZXWAIgdJghHHAsQo4YEpayBa6AC3XEMaPsPE9qu" +
        "qgtwTUkxvR5z7Ugu8gzfkKwTSO7SAr3iXiS+/FXgWX32RryErtYccH4Dn+EjfHKd2xW8Ac5EXy9Dj3x14Kvvu25CrdzdSsB+48MB" +
        "v7NGdgJJtiyeuNMxoHLXEFNReLJc3qiMhpwylzaDPaA3urC6LOJf+Rm/v5iZPeIHhXL1kOHTE460A8MYYjX6mUGCIoyXrqvAE2+g" +
        "UoV5YM7DhfG5y1K0OlOAFI/IhOmZoDk0YakOXYTTKD1miBsmh0bjwwSIkqUR156zbVkDhUtLwZCKU1+Sx8aRd+g/Qdh9kbV3glMX" +
        "Z59iphqBU/WD411pPXyvGMIgl/3lr668rXMK93BvnRD17paJpUwbyiC1+BR12ym2MsOAnpSId2vocwSDVmizoFFeXPG0mhbKr6q2" +
        "vI6E7HZ8TDhYa6WkX7HcbGfjOHc61nYW/JRE4Ka6plVLk0wZNEkFTp2AD56MwSsN37a7NADyrWFTTsTRHhx/XA/nZcVxC3dboWQs" +
        "SR9LwHNQVzqmQY+e+ajGoFXgwbknkwSAWpWR9nskAGNWxNoveWGTeJL87NAqvAq6gwE47NId/AoIi2tb+KhZlwBEmSIogdS4ClGG" +
        "IAqGbvSmC7C3QCOS3T50IG8uumhniiufZmBpSWyIMjGvuJBrxeMKzLEN+e1YR+hR8Kfo3htueKpy9/foQCYwyOv3VuQSRjtKGiOp" +
        "Ff/fsTtkMKX7+cLck+MTZivTj3s11F5qZzkzeVgHr1xxSTkKcmcd4R7qVo5V4zILUYRwBsvnfraulvog6Up8l857dPJhipZaFkyV" +
        "sJzICB+9Ech2FBDceYhAJ8YZzCWuEYm0EwAhJQwT4bJ2cLwvt2WSL9XhjE6UcLMbZKay7GYFKbghYM/no9EwviyP2hSA4+DHf7qT" +
        "UiEjoLVSs0dkOW14BYV3KL7K3ECVtsZtVL8PAXWqsknRvtt6zuCMdWWTuGYpvvHRcrFtlro5XI8eGS/AsnrrphVTzsx/4jD+JQEZ" +
        "wG1ycLr1Ql+Ey7qwnq8x/tMPCxG6tGtBl0S2cSJlWBIVfI8dhJxO9T9nGUtdHTgmE+1F0y3L9JQUzAiv2+EjO/1z7xIZgfB4nhdJ" +
        "+KCZRH3QNv7ejKK3GNoEX4hiXgHkfNelJrfMkvza6iLZO02EDcokdv4axXgyICzknF1BVdnoa8WPT/KFSNIYISAgc1bqKK91nQMF" +
        "YCLA9nvIMxCJd+vzirXU8bHhMfRD7lFPAtxeThHq9dUszCFzSvAL2dpA5kRob/DrWXVAUqdDEh70XAn96VpZvBH/J1Gz5ylA0rSn" +
        "6NFz6kVRgQtyEHHcHt1hgD0i39o/2EXLyVJamOkidP5dN4i60eFuLNNfWerHDpYFVUG8jAOlFGtyEDp6bJPzOVKTYroAV1/XiOaN" +
        "5NEUBlBsZRHQ/a15EvuRqJMPWDJJVpgkXosc5I028PmLaV7DwHRxDTMSjxn3ccHdbzoRGj4Ja5WrkUIDm++G2Q4X1VyrcFqAIn+q" +
        "+UxV1jjRaWbgBwAUr5l5t+dCv3xlNv6euztstTsqP9Bh6NH7zWU4gGLj34ASo2FxdnkhoH0vFsmklA89rZjgN0GGezwM/aal9VtC" +
        "D0MyE18dnSqd4yBNSUXaJQQlfs8h7si8S9eOPjxLf1auup3KBxCe2eE7SvjNmrcVEsjW5YUraWfFd5qg8vlOBHlC8t1iaYXkz2j1" +
        "JJjboYnTQtHxfrd45FIFPRJxgqKxwJ8rYitQBCDRNtP6cyMzli7tSGwBz3JhgSElzHSaQd1Sd6g97JeBx0JnK3Tnzfjmu1fY9o3F" +
        "BUV4x9NiE1UOAcjdknyhC1DWYUdiPOTmJtGPkNuw7OjK/lZOWwvpvBrFqOskpxrec43RgxXDJMRUHNlm9ZKSiyIzmeU4bdrT5Joo" +
        "MqEBd06yoE5JcVRHrV6likXnMP2YfjPj7CXUGE+qtj2SNdppHWDc3EDsB58eWEG3YGPu2bdYe3Ct+YwcBWnYgxLzaLLt9f7ftKMC" +
        "mgfFiQiHTXGSHTH28nDa1xFf/758L5dIWWvVGlqkm9940ekfDqt8saTatul2wtV4ohtDgXe2hgPU6PlIEiGvV+EDEI2wsWqBvvRo" +
        "aUbyeN6GFB0/NZGZZbRtcbPi9Y4zFs9/nb8dZN9DKdJYrQIZSfvQjYU16qAJoUiQ7FRrxOcJvrZi2Hfs4XlwNauL/QdANMHmHa0j" +
        "rXmw3kFWhqXfKPdTPN3Wnv0DgsWKs5JBFi1B4lz8fUBJefG42URcVgPhlZR+151kWYWdF3sr5Zrztp0blqZePaMOKf5f1QxH6uMq" +
        "SFZwNGTIgs4w6vrx20WP2xu/pgX9tI/7UqUoMwH/QkXn7a133nbZbK6o7yAgs4FqEIROd4VYJUhq0rFW2xibDEEI6Kt6oIM/NNAj" +
        "xJy1rAQv2x/hDcylQY1slhxAwB0RYMHdDoFkTih/tFhaelIVbUWTQSV8dToiBTbUqdvyUbYfyMFmfkJPFoQkOmMhhYD91OV0xtFm" +
        "FmHX0cEN4KnN4SdOzS46u+zkgjaFWuQUkCsrnZIeu8zEXBDqO6B85p9cD0wuiu1GZhnlXuH9Z+Gi3lYnVunFNDcCbrDJ9DcGpMrw" +
        "5cHLBwap6yeP4KuU/YeStdbYZqw/nhCzWePbeWY3i0+Ye6aw85052iPEdtB7CKJg+qXGidVVAYAwzakHXwSrY7z3RWMMMNmcwJuB" +
        "d5vw9sb1BqOhRiVDBcqfGNVjYLQL3vh8eiwgMIoJni0eBYV/GbHxMzCBBqoBZy5xHmAechYEPoxh8gy4LN9H1aRCkd7rmbb5c0tF" +
        "ixrcXiEFrLEp2it8lGGxbAQSBzZK0fq8IQ33mzsl7qUaLimMbaVgO9RPPlT2CA2lU1fpVGHLXwO1jgBKZ1uJRxxBOVWNqsZM3Egy" +
        "mYl2JcouAA0dPuoT+I+1VhynRJMJZ3UoPLY3UQy3QHs0WVYgpQy/Xktq+KbKFuEE6A3s3ef+Q1G2t+eEf2PTrL7MHMGPESLwaOv6" +
        "0hP87YLuN0q99+vEbRNcmPlbinR2h1s1n2BzMju4Eb/NtR2ujokrpqYaT7GMS1R6QF/EgRaA3ExGDzokw4urWdV1PMzfolVimiMG" +
        "NZdbp1NxKck="],
      [120000, false,
        "AAAE3EGaI2xC39VZthAf0dnK1SHG0Mtv/1pYoEARRqsyRfFMbk41URY8jpsuwad7PMqxKA55TcMzb0oaQ4V6DGcdrQtKLJt6h9rp" +
        "/+q17WaeuUigM790GCgGb/f01NRoy+v/Rid165NQ8GZOG5EEK33yFSrhbAIei4fzbNfv/yYpFY2eX+cBDCd6ln/emEMlWlmv5edj" +
        "9670Kzg7eZL1gXUyDhm9nr1lBEG5zWfWb8QtfRi27VbeGt920QkRVnmUW3tBDZFopVPXtqaDygvDAi6rmHyBhhKzM81uStN8p/Gx" +
        "OQ05DEggOzvbCZSKvElGHgyejl+BDnuve48E7vzksFcRxM7h+zL/4mjpxvDGQ66vPGgGhz/0pOE7OjxAaDd/TiPyXsFiX8VGPo5a" +
        "eSD3Wa4MBThY4KoLIYtek1kmveU7lJsaychF+YOqOOhLlN20QOblXq4XkkfejPsL9VubN5F0uZfvofu/dLFZkGxEnRf2YPecSmDY" +
        "DljEgjvyYjJcuCpu/5eoXG613UnG/c+SxIvIsS/8ex2llTX7k4Iz+Ep2HI+E4YUEXi1pAnr0yQ3o6C04yuOhe+3pZBw1sJ7FK1uH" +
        "Zm8wStXKgyfdVg4nzYYQuAb2cYbiWuIOBddCwU8nQu5TETQUsI4jBU0Blvul3x8cKYrCz2XHckGGj8PcKwbKr8H1ZOgrdDNpCZtj" +
        "PVwOCFXQaBUiAwbaMdF48K21zAtRyfP8P9HwpcHDsi4r/b0R2Pr7c2cBGc+utezLNegPuWBx7duvXWisawWm3EerMgyraTpci+TZ" +
        "hxMs/CuibKle2ixpGsbX8hh5hCnsDAAaDQNTZI1Vp4OkMVr2W+QQ9S+HwmM+9RXEfn+Mun535G3/hEpWLRJLXkaSMbXn0Efetr53" +
        "0guWQHcfo+m9PcBuLoWNH8J/R3SLQhmGCoP8RkxvAtr8CEhRcf1K8pO0WfKFQP+pQuAKuxuq+saXfHrPNYgx3Lbff3Yu+7T/W6Od" +
        "+mtJogyH3WslBNUQj2sGw55C+hCNQMA5E2i1dXMLE1NIGXK/KDTebXJIyAfgzTu/o456ac2RMm0nvOXj1j8iWzuo5l9beoWWhyGP" +
        "D8j1pN+cR3NB83Ub6AtN+zMuXEUWHvdU7ZK3cLtlQWcuZJg8DVKhjBHlKRmOfby72Ig53ElOhpGrTpSWTZQTgt60lpXxTmPNdlar" +
        "GuP7clhpIhjJCj9wzuUZW01QsrmpXNqPjLROh9i9OCuOn53+UmIfrVWs5GiQvPzuj7+HEg2OAgIWvMzeikDuoLgNWPpYmHFDQh+Z" +
        "dBRY8a8RxiVfe3zveLFIKOYFwudqHYhKOO9i7NzzVKX4Id0euYJbP9FciJosEjQUuO/v64ufGH803+y6JrVEVzS4C5LRk0ik9EtU" +
        "HDMA+JqSuFFNyHLQW9C/V5r2DPP1+TWzpA2qf7sHG+Quh0NOGy2TviDRWRdsKIwhwYMRlj6oQ9U+4ASQhl9j+HNbniqtEa5z6Oc6" +
        "R3Rbs/wsmtYmCpVJIGyaSaqLe0YzsU2B1b9eAMfe91qHcPcNP+7nYs2jpLGW6124IFK6DBtQ70bJ8Zp0/ncrZUdN0xuPLakenVqh" +
        "WzLmSjPvdaOSLz6N8SU7sqfIi23eaiKB7gM2E7/ZBcX68yPOVBnGDqsjEc3CNPkg"],
      [40000, false,
        "AAAD0EGeQXiEv+3PvgjdhNLehiBNsSarKAp0mJ52c89gcb1PxB7R1evEk3ii/36fkDqQ94GGChNyr9F1acrXRsmVDfmkec56NsQU" +
        "G9tSW/kVK/4bNJ8sHy8tB3gKDHDURnyQD6BqTb97OMDjedogSZNYbbG+tFbCyaDy5Hz92Qm09vxlNaA695zCex61DrhirS5qucs+" +
        "BkjCxRyNes9OLz7nDSNsONCQPeU2QRz1/846Nc7T4NZ58viK6rTdRllX+qRIN6KV6mmnbtzrwAhG/PSPC+UWxIvnCL4dYvxRUWgA" +
        "b5N7FAlsuZ1iArimFea2ppsFB49Kc8D3PcaUsj/A5nqiL/rfKQltGebig96IBHZFp7qZ+siYlIL3OTZBkfPGKLKJUYV9hZ+BHqnV" +
        "9FWFdU6mq7eiEWjOTssKj82egdxVy/4/XffxMlrsoFiIewr7ynRluA6qG2U/M685blYudzSSgAhFwC2/HNB17vFpnGa8qrcAOvYI" +
        "jmt08heJQ91e1QYfLrsOp3C75NMN17XNc9BCmpdj0MvceOUs20DdsOyf/tf0touVMNmKvrRBtUjeWAJ2qPbKmPV/LPXmeV6KQRbQ" +
        "lFbjmKAkj7w7Zs9aX5zXDmk38xhFc5RgXp7rnaMXVi89aQ+v123vCb7THogHsjOltgnUcwHBHJudukTr6AbnvN4B5hjrGSSWrfWm" +
        "ucwJjKN/q+pIW6PY/hYc69pXEtP/50ztQMg1ggngZ8DuPRs1Vblzvwhw5hOzVCwJnhqKu102/Mjmw8SHgX/eTmVfSU9Mq3Yi/Uqb" +
        "hO21ylLtp/4a956XrrWR9d5Ef2NSyohDeUbyHRF/WQydOCLW3MKWn8i0d7h/SPdxz5Lhd5xIq81SQ9jq4sP9Soq99tEDFjxLoyhg" +
        "sug6edBBdVuI280m/0/icmGqxhluWSncjGcZHiyAkZpOhPAupZ6gtivwRBGM8zqenACSJPD/kONxb3ft1GcIhOjRHn5TaPFTy4uA" +
        "FBtQHZsy9XLHPo/2X31bW6FopSG3xAYBCTfmdDeWI8WO4a/WHwkEudaXbQ7Tyyw0vkVnG+NVsFDeK2hN5V2xcbbUjk3QAEX8maKl" +
        "33vIcZmAQ6SRgo6da3rXD6RR6xZ7+fab64HebWcQoS1EB4GUKYI49iU6PF2Oy+VXuXycUkGV53nbW7AYEjlvazfviREKxzCMQztB" +
        "IceNT52hEUBTePzfXA0XFzCJuOb94Xh3oKvyWVVOZM8lC+9y50bMmghZ9AHuxmFmymCR65oj/R6HKWAd0BRcMcqotCPNYwo5SCKG" +
        "/0j1ufk="],
      [80000, false,
        "AAADOwGeYmpC3/7tgvSctX7MA7u0O+RSEb/6k+/2KrdUpUMcMvw+7+lFtHt40/mcYyi2PCn5RgFLWwQQ6snsFCQMmt1KmGKqANrF" +
        "N3DAdu4RQR5mf5NymasmtNS+dRJNbt3ANktzAuZrRcev9mtmRXgtoy/IOd7+8rSMA6w68zuxKmOoAjFGSO1h66LR9j9Bn50RxA03" +
        "mIdCMjurfz1cEO0YqvikGFDo4YEys3TBQoQOVbeUvgz40VRRLa/eep49DhL/hBhyWoMB4ndTC3HeFRJgJO6NkXjzWuqMEP/SeFyD" +
        "dkn313njWN6XTBWONft30LDn7iljvQcvvYNc7ATdveoPMnPx3Pq9OjHdhKKEJs+y/jUj5w09WUiGK4uJp3axM4chBla2Gug0GlpS" +
        "TvEHmVwHMlCA1a55t5bomulcBNRyRvhhEYm2tJ/tf3rX0+7fBp7LFro9yZs6VObKUPxOCKKHLNZEanaANDy6NtDKyJ5bVdUsuuvZ" +
        "lMqsXrtA36gpUqPPeUYznleB0KYk5X/VBpH2VJEQqv4P5kNqEdfZe2P3zCqpOlP75fM87tc8Im5Rco3tcEGVhMTjJ8hvV0Mp38QI" +
        "cb1uAfy7B5uEIqmYeTj01Nk/5tWKXXYARj04oxURfOiRjwh1aFlPkOc9fvsjGNI8Eq8cxw/avNdmTBSjO//nvAQ+DsOgXKwI7CjX" +
        "cvQyzkAc++Ij3nLRS7gILiFand1a68r4Xm0yA0YUGsk/TQaqw348qnrwkFQ5K3R7Ip3KVk8ROlCqFadmpKkM+Lf+oXf4DyF/nlIx" +
        "n2MsvU6SDwSYkQAWf3xzN5BmruSa8GIDEwsB1UMk3w3czSJsiwvhqD39xXolN2Pau1Lw/YcdS/42m1ARXw4fDptHXqN33SXY7OWo" +
        "YIFk+lieCD9IWwnTyasnqxu13jTMLWEkl43Cfu6xNpVjWifDNgkL/pX+hCqrNZx/A9h4KctphVBpiNBKTCfaPDjeivscEXHK+rQ4" +
        "wxuLcwxvwlune+OfEj29xoku2tIncX1GvGbM3/q74du0xm0UGW9ZjfQ0Hk4BPMJ9VMLpEvji91EKk4x6MvC8oSiKKab/otlgtsb8" +
        "/tS3S8zA"],
    ],
  }
];

for (const s of STREAMS) {
  await run(s, false);
  await run(s, true);
}

for (const codec of ["avc1.42001E", "avc1.4D001E", "avc1.64001E", "avc1.58A01E"]) {
  const s = await VideoDecoder.isConfigSupported({ codec });
  console.log("supports", codec, s.supported);
}

// A sample in the AVC format with no avcC, a delta first, and an avcC that
// does not parse.
const base = STREAMS[0]!;
const refused: string[] = [];
const decoder = new VideoDecoder({ output: () => {}, error: (e) => { refused.push(`error ${e.name}: ${e.message}`); } });
decoder.configure({ codec: base.codec });
tryIt("avc without avcC:", () => decoder.decode(new EncodedVideoChunk({ type: "key", timestamp: 0, data: b64(base.packets[0]![2]) })));
decoder.configure({ codec: base.codec, description: b64(base.avcC) });
tryIt("delta first:", () => decoder.decode(new EncodedVideoChunk({ type: "delta", timestamp: 0, data: b64(base.packets[1]![2]) })));
tryIt("delta typed key:", () => decoder.decode(new EncodedVideoChunk({ type: "key", timestamp: 0, data: b64(base.packets[1]![2]) })));
decoder.configure({ codec: base.codec, description: new Uint8Array([1, 66, 0, 30, 0xff, 0xe1, 0, 9]) });
await decoder.flush().catch((e: DOMException) => refused.push(`flush ${e.name}: ${e.message}`));
refused.push(`state ${decoder.state}`);
for (const r of refused) console.log(r);
console.log("decode_h264: ok");
