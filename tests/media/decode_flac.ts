// WebCodecs over FLAC: stereo frames from MP4 with the stream info as the
// description, behind the marker and block header the registration asks for.

const CODEC = "flac";
const RATE = 44100;
const CHANNELS = 2;
const DESCRIPTION = "ZkxhQ4AAACIEAAQAAAFGAAMNCsRC8AAAETpEeq5zAAahIhtqIz/Kr5tE";
const PACKETS: [number, number, string][] = [
  [0, 23220, "//ipqABISgAAASACPwNbBHMFhOYkK9jp9rAGV+iwS8AAZMMhkJQwhJMJhDCTDJknJw6aWZGVKRKUpZSIShEJlCZDhJJhIYQhMIYYQkgZJMkoZQqc33ulQuneZZh8kKBwkhkkIYYYGSGGGQ5hTIRDLksumm8/Onyc5CwyTJJJDmQ4YYZkmFCTDJMycMKThT0KBEMlCmUmwiUymWVDkp5hpMmTISYSTAySSQ4SHCZDIVCZT9CtKdImJZulQIlMhEIUhQlCYQwkChIFCEkwgUgZJKGZz0l6W8TcQiXlKdDJKSZMMIUCgSSBwkJhJJJhMCwoZnmU+XpcspQpZkQIkLAiGTJMhQpDJJTJDhlCZkmGTMyEQlCUpKFM5lDKFlPSWFksoETMpKE5mTJhIUMkkmEkMMKBMJJJkkyUKUKUssiUiUoml0pTLMMhSTITJJDCSQkhIZCEkIYZJMzKaZYhbt6kELqFLwqE8MJgYYSGQMJIQnAKBhhTgAAf/A/8B/0P/hX+0/9Q/515iG/7Tni85qgcODKQE9+e4AEgFJhhCcDKENJAuGEYcokAgphRJ0/ApEkIJgEZJKQIwMoQKoECpDDYQshLIGcKEzSFIXAoULDQwuFJCIUOSoFDEoGwpSFUk0lkkpyBQoFAiBhSEmYQsJhEIFQIUhxIFJkTOWTlpuVlhEPwwiHIRCQKIECkwkhQISgSZCGgYVDCQrAkYXmoFGIXjCsLmESSGkKSFQIQpJJIUhgTIYSFJhKBSSZELDpzoRAjD2GKEKITyZSE0IYFQNCaECoSEmRAhmhJ5JgUQhQpLCFYHz4dCGyZEJ2EI8KHQzQhEpgRAjOTQyRAw4GGFAkyE4EkyEk0Ch4aEpnKhpWeIFpwrIYhMoUJIhJhmGGBwwIHAKSQnCSlA8MsxCRKFcsTIlN8hjJpJhmGQoTDITCYQLJIEiEJySkmgSpCR4aIaUzc5IhyhQKSWBMPAwiEmQwiSQycJlMIVCFNIRJkKUCSIck4WBQiBZOkAgzOFIhMEgWklk6FDCzkhOFAmYV3jQ=="],
  [23220, 23220, "//ipqAFPSv/lABcATQCHAMYBB+Ym98maD+v8/+nAQKABMJnDzylC+lnEL9MpMLOFIUIUChhMCgUDDCgZMKBEMMhEJhyRAoU58IzlDJcwiEpKQiGRCaBYYWFIEQKQsJYFJJzCYZJMklAiBmTApOZQyeUCJz5EKU2mRKHoFhYUKTDJJJJCIEkmEMJMMIUJkMJwlJQ/QulKUQxCMqcodCk5MhkwKBhhkMMgTDAsCYYYTM5mU0Lv6WhZTScoWHCk4ZMMkhQwwoTDhOGFDDMwpSnQpyk5ws5w4ZoaFNDKZklAocySwkQOGgUKQyhDJhQmGFAoHJQhLOc5IgRChp0+XTEIkicpmFIUkyYYZMJJMJIYSUDMMmTQpzpCCEQsiaUtIks2U/w4UJhkkMChA4GEkkMhQhQlCcCIZEL6ETGWlZGEENCyUnJyThhkkKSTCZAoTApCZkLChM5n+UyULhTTmUodApJShzhYUOYUCocJSUMkIhmYZJhhQmFJyZKcH4IPvAfRw92h5sDuIHPYOAXNfXfphzwuvM/3ZsBAO3hfAACTk4Q6EJZIWEQ9MThG6VPElCyF0CZmSZDJMAmBkkITIThAsKQnh0hYanhgiEKhHl4RyWEQhZMkySQlAkJoQw4SUgQuEI5DwqEuGISiTNkpzKUnIUOUJSEIzAlhDcCROBShJIhChkSBZJKTJC4ShJIhCkwpMmcJFCBEyZ5lLMyAgGFSZgUSAUyHhmEzIE5CZAlhDoQoFSE1Cmd6FsxCsvNIXIfAlhCTDJDJIYSYUCEiEhDQ5JLM5xIga8IshQEJEPnkzwlhCyB4BIhgQpDDDIcMpA4eQ08z0k7DkZAqIEKeZOQzDQkoZMhKZC5JJEmUMoUkKgcPJhnIEZIRkNAikJQkTQKbhhUkiQxISRMhoSmhCoSHMCcCYSBZDApQIUwIRIHDKE1CSOdlSSKSR5SUMSQ6GYQpJMIShIUIEMwhMNAkNDOSdCEVM1mCTKJDidhUJOFCaEwMJSBMIZkChCIYTISRCZDYEshEQIVodw=="],
  [46440, 23220, "//ipqAJGSAEpABn/C/3//PfmISfsL9ZP7iBWoACUmhSeSpy5yeUnCUOSYZJJKBDhMISYQKGEmEoTkpocKZSnZU2XvIyWaBSUMmYFCQwhJApCYZDJCZhJkmYVDQs0xJUpiTs7CpkpJwpChMhMkJkCZMhMkkwmYTM5PhYeWbNCmUpKhTSFhkiGcmZDkkyckyhJgUKGFDMMk5CyTSFSeaQsy5nTzznyWZockoSkwkMkKEyQlAkwMww5IShQwuHllLQohf36dCmQ0IUkmEhISSEkhDCSQwkMhQmHOQpSf6cTS/s86TyQ5JhKBwkMIUgZDJSEkkyFk5zlJpNJZclyJKw0/KEpMkykMwlMwoFIZIch4ZJMkyTJmEpMyaBScs5zmU7ClmcoWZKEycMwnJJMCTCUCHAKQ4cMnDk86HoWlLZE5ElmnmGYUMOGGSGBMgYQmEkJQhkk8PKcxL3iFpdJSnAqnBXYCyIFpQLYgW0gtgBaLzEY70EOtn8wwNUFwANn9PwASXQpShwxCUCIeFIEskIhJDQKSFSEhTA2BYRA8k5mQphQyhmhLAhAQkOSklhEIRh5nNJTKRJQMiQsNDDQmQiEww4QwhQIgSScIYQQJIhLCXOUTyQQpvzEJhEksJKHJJkJJCEKSEhQkKByBzCIEs04XKUxLKoRl/JaTDOEhEIZJApCgQmSQKSGGSQqGUyEQmsN5UMQ3hEoZ0JyeEKgBGSQjCTMJmQKkk5gRMM5JEJzCyTQ0IkJiGBEmFMKFw0KGwLSegWQihmhIhYdDhyEzCGTCQmUCYcgcDEMlnhENIh9KSCGhULCKAaIGGJDmEyBhCIYBBAwDgYQyBSBhkwpOTMSUuRKUiXCCXspSmTIUITJJhChgTIFhISIQJyEmgehQKnKWUYFIJlmmhnmGIcCkCkJlIFIESYELDQmQ0kLCUkLCJCIckiShMIhocLDNIFhLM5JIhmBGYEUMqQpKZmGUIZyEmSZJhmBYGZJQMCwoGw8pIhgnaw="],
  [69660, 23220, "//ipqANBSgDnAFv/y/84/qH+CeYnVMeiDXwcf6qgaCACETPIUMwyFAkkhQMJgZDIZCgUIRCShoFhpKfOhp2UvyRCQQLDJQiB4QpMmGShmTkoUJMoFJkmSZmFChkyUJSaBEMQCJ88p5pnlJQococoUKFCTCkCkOBQmGEkkKBkmSgeSkImlJs2RN6S8oYgUmZMyGSQwMMIYGQJJJDCSGYYZKTmaYmyKRIhZbpSc5hZCZkMkhgZAyGQKEyGQOFOFDwppQpSwiGIaFmckQycwggaSZQzCkKSRACmFChQLA4UyUCIFJzCkzzMmcKFnDTLNDmhTynOeShwoShklDIUhChDAoSSBEAwoBEDMKGZKZQ5SIEUs6WRMECKU/Q0MmTJJJJIZIYFCEMhMDCYFIEQ8zylpSRIoVCDlZiEZyUPChKBMJkMCYSSGEkkJhMKTIUKHOEQ5S+RD09CJKToWFhTDKHDCckyZOGQpMzJmSkIhCgcJQ8NCkoTgRMPJnJQ0Iw0ynk6d5EbyH3kWfJMeT58r75iHzc3NdzwAW1UWKJBPhbVEynQ6ACPDUmmaSgcyQyEDSBCFIUhITDIQIwgETDKSFMlTAKggTeVNSlOkmmGwlSE4Q5CZCUJIQqBIUPCGWHQwiHJlOJAsQnSSKElmSUpCdIZCeYUmZklDJJlA0hhNJAkSUwDYSyQuGcwjJQC8gVM7DEkpCocKFQmeBAokCFYQPDCBlIGGSHMDkPJLDXCjJqSyRkokhGhDRCckkpCE4STAwoSB5CEJwhJEhSHPIRDrDHJFIXEJGZ6TJIkh0kMkOGEJgUJhkDZAJEhJSE5Jpkl8krDciSFmaEkSnJNCSnAoShhSQpMCnJOEzA0lJOZOSQ0hTMNMhSFw7OZEkiSWaExIaQJBIGThmZDMhCShDJJKBhOHCFEw4fIhhG5cCqGhGU0LQ5Mkk2BDoBDhApCEKQkhDQySnQkwSSRMqESnszrCROc5JpJDJSSBPCECwhQmSTMJJeBDEPNh4hDIkI4SMMTCdk0JLIchE/U"],
  [92880, 7120, "//h5qAQBOY9M/hj++P/XALQBjAJfAy3mLYSeZHQnj2Bhj5LAaQEEDgUCIARDChQPAiBQyhwlAIJAggESFCnnlKEEAghKaBBPMv5SVCIcsIhzMwwySBEAIhDCSSEJCSBhMAiEkpJERcuIymu+2Tnd0YQYnSalSllQokSEUIkQkSBYiFiSCwsLCwtExNLVXIyd7XGI5pzIya2TsmsssWLJRJEiQoLSvYMeu89bz61D1oXrUeYtKq10One2aJtvn2ALBaEhYoJhFhCwTCgsJQpFFExWJldk0YjTyGtej1fZGIyMRkuKLQsiiJIkSCMBNESIpEQuCsUUsTSksmTK6tcwQaJxGqjBBiQxaTRaSilQmLExYmFwRhaRKULJMCaUoorEstEZQjEmEyYIMSTEYsmJlk0pUyak0mVquJojJGCGEy4IwWWAkzY="],
];

function bytes(b64: string): Uint8Array {
  const text = atob(b64);
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) out[i] = text.charCodeAt(i);
  return out;
}

function digest(data: AudioData): string {
  const parts: string[] = [];
  const frames = data.numberOfFrames;
  for (let c = 0; c < data.numberOfChannels; c++) {
    const ch = new Float32Array(frames);
    data.copyTo(ch, { planeIndex: c, format: "f32-planar" });
    let sum = 0;
    let squares = 0;
    for (let i = 0; i < frames; i++) {
      sum += ch[i]!;
      squares += ch[i]! * ch[i]!;
    }
    parts.push(`${sum} ${squares} ${ch[0]} ${ch[frames >> 1]} ${ch[frames - 1]}`);
  }
  return parts.join(" | ");
}

async function run(label: string, description: string | null): Promise<void> {
  const outputs: AudioData[] = [];
  const decoder = new AudioDecoder({
    output: (d: AudioData) => { outputs.push(d); },
    error: (e: DOMException) => { console.log(label, "error", e.name, e.message); },
  });
  const config: AudioDecoderConfig = { codec: CODEC, sampleRate: RATE, numberOfChannels: CHANNELS };
  if (description !== null) config.description = bytes(description);
  const support = await AudioDecoder.isConfigSupported(config);
  console.log(label, "supported", support.supported);
  decoder.configure(config);
  for (const [timestamp, duration, data] of PACKETS) {
    decoder.decode(new EncodedAudioChunk({ type: "key", timestamp, duration, data: bytes(data) }));
  }
  await decoder.flush();
  console.log(label, "outputs", outputs.length, "state", decoder.state);
  for (const d of outputs) {
    console.log(label, d.format, d.sampleRate, d.numberOfFrames, d.numberOfChannels, d.timestamp, d.duration, digest(d));
    d.close();
  }
  decoder.close();
}

await run("with description", DESCRIPTION);
console.log("decode_flac: ok");
