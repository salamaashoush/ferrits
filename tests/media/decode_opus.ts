// WebCodecs over Opus: stereo from FFmpeg's libopus encoder in WebM, with
// and without its identification header as the description, and five-point-one
// under mapping family one, which Chrome reorders into FFmpeg's channel order.

interface Stream {
  label: string;
  codec: string;
  rate: number;
  channels: number;
  description: string | null;
  packets: [number, number, string][];
}

const STREAMS: Stream[] = [
  {
    label: "with description",
    codec: "opus",
    rate: 48000,
    channels: 2,
    description: "T3B1c0hlYWQBAjgBgLsAAAAAAA==",
    packets: [
      [-7000, 20000, "/HBftxBqousziVls96KcMLEkTiBroqdjyTJGbIdcn81BcsOB0tidGF9YT70WxioaLyfh8LMRQIw+a0taoFGccTZOZGDeH3IIKloe78R3ajBHOwm8Rcf/vmmTNtCkyT5z5Kk5SZ+vi5lZoLNWA1AoKh12U7qQ0voMzO0Q59EQ59Jx7vVIlLXnTI6lIJC71M6EVQM5cLzpYsg+S01GCjLH2pmM98RUDLUKKy8Y4KgvLhMNDt7OIUlltKSVspbVuIkimP+ulEl0jQYPNJES07UiFxrQja4MbwczqLYTgWyyDwBdT8zHcHPq/YnhcoY="],
      [14000, 20000, "/Mb48hZ4/wHc6GzsAeQNGgo26XnbhNX9X6+B3ek7DF2orxmj1J3fJ7x+87zJXnBFkp1j+Kmv3LVvRIiBbiY2m+m27lHwGmCjlPw29addCdeULm5XYogc+xarwIiXDZQnbhAV/MfS479IP2Bo6qUYqp2xEzK/AfFx+B/o/3pbhVMZwlgkCZjfwhLw/69gRMB7nh2ybJxwJ8O7ZWmzgVbuFxnJ1eq19lbMJj9b"],
      [34000, 20000, "/MW3+8uf63NL/I9p3r7zLFv/9m+VWuussj77L5W8lZcAitWYhYVVMumNGa6h4kSe4kuQBvJ1Kjbuh4J5PxHOP2hlNlB5ZkEPnygXZ8Gc7neDiDtxDIHulCULQGtpLdcIxv+DN4kIA1W2j740VRqZ/O9kTeQdIUWf97yndDnaZbih9sop6dMbCKHaHr+0C/LWJ2WXHLXqOZSiRqr+9h1OL1s="],
      [54000, 20000, "/MJ7MBwEREPHq7isBOuhfpEqFSRG2dPvhKxMRaZ5NXbVZl6dFR/2kLn67GLwWP6Q4AUBJs4+XTldAAmZEvUzXdT9APNwHXDk88J7QtcWvXIBEIisxwNeiHiX4ujKGEfMnaDrq1rWwu34elYY+iicwSpQj4vvfBKx9sXGCVL85NvM/dUXiVe/DpM1jh9TLioHOqLKepalci9b"],
      [74000, 20000, "/MV0/3XCT6Ti2j3qKpf1GI6RIMTF7iRiBScjber5TJlPafK89LHkgLP9ELP5ZeX42igiixpaqiBXgeNTsmcRW7mbegEX0BImhA85VqRsSkgKizJlXGREVL4wpzS2KM9woP6Co5i+waJzL2Jnzr77D/JdraL2CfTvq1CHsewaXfu0olM9iQB8uJMoFa8YUppb9IObF1beDaT2Qui2BKfNlnDXWw=="],
      [94000, 20000, "/MLbcILW77xW0hxbpf9XCTsvs0750OICz+uISYUXq9aqdo4Fkd4VazapcW0DY2Qskt3Xk0rMi4Feyyf3nqFUUan+sjoumhvpVC6YZy8Yo+4eFWRcYfH5jhFSOxNwzTzOW7uhfKmLQRbR3eCs1bR/Dj/+g9EM7njkhKF6VMA59t2NNPctytRqFrLajiqDiud4xpYptPAteXHj+hsvIkNoULfPg1s="],
      [114000, 7000, "/H4A9z4B7P2uRvijPAjxZ/D2cj3ckWFkliWpJY9JG2ryi4iQmUNzAvtv8UBEqMU3AvIk2EI1Y+leFAJp2rYZcM/iJTI2/l2ijJfyCRAbwmiw5khtrBa3td8rhMPcWh/bUPIUvfmZPR+qf2WmdUvMBgAwS0AAAruvaIQrzSH+/lkSUzclAJyRZS0uwMtxhoa9c3JQMmVyJtYnukbsIW/EtAgQR/3ap2mP0kvfBFoe6I/ww+lOPI4Qd/afvnY3W522xut1fImydmhckXVJZkRVv0t60fVnfyXB9xuvBNIEDfYFqhzt90qx"],
    ],
  },
  {
    label: "without",
    codec: "opus",
    rate: 48000,
    channels: 2,
    description: null,
    packets: [
      [-7000, 20000, "/HBftxBqousziVls96KcMLEkTiBroqdjyTJGbIdcn81BcsOB0tidGF9YT70WxioaLyfh8LMRQIw+a0taoFGccTZOZGDeH3IIKloe78R3ajBHOwm8Rcf/vmmTNtCkyT5z5Kk5SZ+vi5lZoLNWA1AoKh12U7qQ0voMzO0Q59EQ59Jx7vVIlLXnTI6lIJC71M6EVQM5cLzpYsg+S01GCjLH2pmM98RUDLUKKy8Y4KgvLhMNDt7OIUlltKSVspbVuIkimP+ulEl0jQYPNJES07UiFxrQja4MbwczqLYTgWyyDwBdT8zHcHPq/YnhcoY="],
      [14000, 20000, "/Mb48hZ4/wHc6GzsAeQNGgo26XnbhNX9X6+B3ek7DF2orxmj1J3fJ7x+87zJXnBFkp1j+Kmv3LVvRIiBbiY2m+m27lHwGmCjlPw29addCdeULm5XYogc+xarwIiXDZQnbhAV/MfS479IP2Bo6qUYqp2xEzK/AfFx+B/o/3pbhVMZwlgkCZjfwhLw/69gRMB7nh2ybJxwJ8O7ZWmzgVbuFxnJ1eq19lbMJj9b"],
      [34000, 20000, "/MW3+8uf63NL/I9p3r7zLFv/9m+VWuussj77L5W8lZcAitWYhYVVMumNGa6h4kSe4kuQBvJ1Kjbuh4J5PxHOP2hlNlB5ZkEPnygXZ8Gc7neDiDtxDIHulCULQGtpLdcIxv+DN4kIA1W2j740VRqZ/O9kTeQdIUWf97yndDnaZbih9sop6dMbCKHaHr+0C/LWJ2WXHLXqOZSiRqr+9h1OL1s="],
      [54000, 20000, "/MJ7MBwEREPHq7isBOuhfpEqFSRG2dPvhKxMRaZ5NXbVZl6dFR/2kLn67GLwWP6Q4AUBJs4+XTldAAmZEvUzXdT9APNwHXDk88J7QtcWvXIBEIisxwNeiHiX4ujKGEfMnaDrq1rWwu34elYY+iicwSpQj4vvfBKx9sXGCVL85NvM/dUXiVe/DpM1jh9TLioHOqLKepalci9b"],
      [74000, 20000, "/MV0/3XCT6Ti2j3qKpf1GI6RIMTF7iRiBScjber5TJlPafK89LHkgLP9ELP5ZeX42igiixpaqiBXgeNTsmcRW7mbegEX0BImhA85VqRsSkgKizJlXGREVL4wpzS2KM9woP6Co5i+waJzL2Jnzr77D/JdraL2CfTvq1CHsewaXfu0olM9iQB8uJMoFa8YUppb9IObF1beDaT2Qui2BKfNlnDXWw=="],
      [94000, 20000, "/MLbcILW77xW0hxbpf9XCTsvs0750OICz+uISYUXq9aqdo4Fkd4VazapcW0DY2Qskt3Xk0rMi4Feyyf3nqFUUan+sjoumhvpVC6YZy8Yo+4eFWRcYfH5jhFSOxNwzTzOW7uhfKmLQRbR3eCs1bR/Dj/+g9EM7njkhKF6VMA59t2NNPctytRqFrLajiqDiud4xpYptPAteXHj+hsvIkNoULfPg1s="],
      [114000, 7000, "/H4A9z4B7P2uRvijPAjxZ/D2cj3ckWFkliWpJY9JG2ryi4iQmUNzAvtv8UBEqMU3AvIk2EI1Y+leFAJp2rYZcM/iJTI2/l2ijJfyCRAbwmiw5khtrBa3td8rhMPcWh/bUPIUvfmZPR+qf2WmdUvMBgAwS0AAAruvaIQrzSH+/lkSUzclAJyRZS0uwMtxhoa9c3JQMmVyJtYnukbsIW/EtAgQR/3ap2mP0kvfBFoe6I/ww+lOPI4Qd/afvnY3W522xut1fImydmhckXVJZkRVv0t60fVnfyXB9xuvBNIEDfYFqhzt90qx"],
    ],
  },
  {
    label: "5.1",
    codec: "opus",
    rate: 48000,
    channels: 6,
    description: "T3B1c0hlYWQBBjgBgLsAAAAAAQQCAAQBAgMF",
    packets: [
      [-7000, 20000, "/OR8r9x+nT3aHcSQQZu6nRkAHfL2KK5q0Dai2g4q32MyYxRQICMGYT6otdrsJ9J0df/MR7kCsfocPeboF0OBmzcLIHBAljIJaYH1ji/ZD7lYjPuOMX6KbrMv//lG7ahkLTA/8RtfhfsjYLTd5/iZhhnYDO4IFZYeCDUptyUQkmv5p92DP8EynEtzDD0/EghC7eqRKU3hTrI6fDnwGUbgSyKOVhVOBBpP7DwUvP24nqLaKgb39DZlv33eVz9I32kiDKAoxX9Et3RGnzwnwYIu1g8wZ4zOJ74J0wPwG0vDb6Cjw2uyURv85Hyv3H6dPdodxJBBm7qdGQAd8vYormrQNqLaDirfYzJjFFAgIwZhPqi12uwn0nR1/8xHuQKx+hw95ugXQ4GbNwsgcECWMglpgfWOL9kPuViM+44xfopusy//+UbtqGQtMD/xG1+F+yNgtN3n+JmGGdgM7ggVlh4INSm3JRCSa/mn3YM/wTKcS3MMPT8SCELt6pEpTeFOsjp8OfAZRuBLIo5WFU4EGk/sPBS8/bieotoqBvf0NmW/fd5XP0jfaSIMoCjFf0S3dEafPCfBgi7WDzBnjM4nvgnTA/AbS8NvoKPDa7JRG3hugRdspvXXed5QJA5C3w3IXGeMWsRl0fzIOptgDiBow0wmiDgfUzI5FHvvHsjqj3IkcLFlPdpgcEWDckM2+uyehMK/4/VEWk8fPQpRbjecLJpgMnLQy0okSMGP0aa/BWP4kQ+ReiBZDrcbaVj1jAWYhKRNLxzbPcSv4AFA"],
      [14000, 20000, "/MDBpClpDl9FWwy06pGhwVrOzm3cyXKTizDLLs7WYPZrXQVcOuS0fu2NrVQrnctpjbXMCX4guO/Jj5AgPRcWgtjNLPFzK9ZipC/rpWqLRenB91Nku3JbDOSJ8etM/6b4qYtWIBJWGLE9yJJnpzYL6X/XxXBATJzrfNVrl66XYv9h57OATCV5Gj7YnadeE7UUdwe3wBq2TartCTwGu/WH9aeH383uM0L7WaBazpqAv7xCIgQAAKCg/6D/8CZzJlzqU9v8wMGkKWkOX0VbDLTqkaHBWs7ObdzJcpOLMMsuztZg9mtdBVw65LR+7Y2tVCudy2mNtcwJfiC478mPkCA9FxaC2M0s8XMr1mKkL+ulaotF6cH3U2S7clsM5Inx60z/pvipi1YgElYYsT3IkmenNgvpf9fFcEBMnOt81WuXrpdi/2Hns4BMJXkaPtidp14TtRR3B7fAGrZNqu0JPAa79Yf1p4ffze4zQvtZoFrOmoC/vEIiBAAAoKD/oP/wJnMmXOpT23hCofeBmNYLwvefjshhZl5bnCIAaIpYYT6Rp+KucV7iRET5Z/cMdYeBII1N03rKtH4rY905YzadPCpZR+7inuapO3KgmMB/dWbKWQbdMioAC9s="],
      [34000, 20000, "/LfB8mrgP9K0qH9zr99aGVwnXENws3/Lm5fJHYFuvZKhRIvBIKd5QjWdpedi5O1DzABZocoN88dmVGeUZ4wzTuDSl19xvvZGlXvQtY0EaVzZv4u7U4fc+rTF36yrdHuR7cJ/iBh7hGQcuhB5U/ni4JFYWG6xqdc3avjvoggJ5NMptvUbtb7WjnubWpwySYoxIbIQdp4l2wYN18RJvOmxqlKBvDLiMMZzgf7wn8FUAD8FySqAGaEPe9v8t8HyauA/0rSof3Ov31oZXCdcQ3Czf8ubl8kdgW69kqFEi8Egp3lCNZ2l52Lk7UPMAFmhyg3zx2ZUZ5RnjDNO4NKXX3G+9kaVe9C1jQRpXNm/i7tTh9z6tMXfrKt0e5Htwn+IGHuEZBy6EHlT+eLgkVhYbrGp1zdq+O+iCAnk0ym29Ru1vtaOe5tanDJJijEhshB2niXbBg3XxEm86bGqUoG8MuIwxnOB/vCfwVQAPwXJKoAZoQ9723g6mcILF2IquGcA46W7rFZDcTdy5JwePK6lSrGEbf4sKn6lEdyVDHVQOponA+R0cH6cl46c9LRptKXgAJjAf4Sd5rTzm+AC+Avb"],
      [54000, 7000, "/Nd+ApooH+CFc17GfxmHGmR+3nAp45En3XOglfi8otRfdbrV+Q4ifbIrl3+bv9rUQIm/Ujlo+qLVQU4ax32Rq59GVQvk67zmV+4YmJMBAKSdgZrBUTiMVL0KO1I/vemsrxKxMbMb/Mk8lYAA88MPDMP5ZEk0h/r8PMj8PMkDLceUtLplcWFvMzvxh6AiKCktVHf26hjcO5QFWvPo/IhB9XBfH2n8zMZ7rjwU6GqmDvZmzyPf7RKDIwKlsDyMl8UinVqKxpuV1A4NFVtSVMASSJA22AWg/6r1qvzXfgKaKB/ghXNexn8Zhxpkft5wKeORJ91zoJX4vKLUX3W61fkOIn2yK5d/m7/a1ECJv1I5aPqi1UFOGsd9kaufRlUL5Ou85lfuGJiTAQCknYGawVE4jFS9CjtSP73prK8SsTGzG/zJPJWAAPPDDwzD+WRJNIf6/DzI/DzJAy3HlLS6ZXFhbzM78YegIigpLVR39uoY3DuUBVrz6PyIQfVwXx9p/MzGe648FOhqpg72Zs8j3+0SgyMCpbA8jJfFIp1aisabldQODRVbUlTAEkiQNtgFoP+q9ap4LwZD5oPSyIrv9AnNFhv9RZSIN1pygZxxNU/2jATEGi8vC8JmKBurZJIwgE+IQzmOmA15dP8PGE5ezj/9"],
    ],
  },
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

for (const s of STREAMS) {
  const outputs: AudioData[] = [];
  const decoder = new AudioDecoder({
    output: (d: AudioData) => { outputs.push(d); },
    error: (e: DOMException) => { console.log(s.label, "error", e.name, e.message); },
  });
  const config: AudioDecoderConfig = { codec: s.codec, sampleRate: s.rate, numberOfChannels: s.channels };
  if (s.description !== null) config.description = bytes(s.description);
  console.log(s.label, "supported", (await AudioDecoder.isConfigSupported(config)).supported);
  decoder.configure(config);
  for (const [timestamp, duration, data] of s.packets) {
    decoder.decode(new EncodedAudioChunk({ type: "key", timestamp, duration, data: bytes(data) }));
  }
  await decoder.flush().catch((e: DOMException) => console.log(s.label, "flush", e.name, e.message));
  console.log(s.label, "outputs", outputs.length);
  for (const d of outputs) {
    console.log(s.label, d.format, d.sampleRate, d.numberOfFrames, d.numberOfChannels, d.timestamp, d.duration, digest(d));
    d.close();
  }
  if (decoder.state !== "closed") decoder.close();
}
// A flush opens the decoder afresh, so what comes after one starts over: the
// pre-skip comes off the front again and the timestamps start from the next
// chunk's.
{
  const s = STREAMS[0]!;
  const outputs: AudioData[] = [];
  const decoder = new AudioDecoder({
    output: (d: AudioData) => { outputs.push(d); },
    error: (e: DOMException) => { console.log("after a flush error", e.name, e.message); },
  });
  const config: AudioDecoderConfig = { codec: s.codec, sampleRate: s.rate, numberOfChannels: s.channels };
  if (s.description !== null) config.description = bytes(s.description);
  decoder.configure(config);
  for (let i = 0; i < s.packets.length; i++) {
    const [timestamp, duration, data] = s.packets[i]!;
    decoder.decode(new EncodedAudioChunk({ type: "key", timestamp, duration, data: bytes(data) }));
    if (i === 2) await decoder.flush();
  }
  await decoder.flush();
  for (const d of outputs) {
    console.log("after a flush", d.numberOfFrames, d.timestamp, d.duration, digest(d));
    d.close();
  }
  decoder.close();
}
console.log("decode_opus: ok");
