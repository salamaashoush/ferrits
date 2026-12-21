// `Temporal.Now`: the clock, and the only part of this surface that reads the
// host.
//
// Two readings and no state. The instant is the epoch clock at whatever
// resolution the platform gives, and the plain types are that instant seen
// through the system time zone, which `Date`'s local getters already answer
// through `localtime_r`. `zonedDateTimeISO` is the sixth member and the one
// that needs the rules rather than the name, which `tzif.ts` reads.

import { readlinkSync } from "node:fs";
import { Instant } from "./instant.ts";
import { PlainDate, PlainDateTime, PlainTime } from "./plain.ts";
import { ZonedDateTime } from "./zoned.ts";

const ZONEINFO = "/usr/share/zoneinfo/";

export class Now {
  static get [Symbol.toStringTag](): string {
    return "Temporal.Now";
  }

  /// The epoch clock, in nanoseconds.
  ///
  /// The whole milliseconds and the fraction are converted apart on purpose:
  /// the reading is a double of about 1.8e12, so multiplying it by a million
  /// first would land past 2^53 and round away the digits the fraction is
  /// there to carry.
  static instant(): Instant {
    const ms = performance.timeOrigin + performance.now();
    const whole = Math.floor(ms);
    return new Instant(BigInt(whole) * 1000000n + BigInt(Math.round((ms - whole) * 1000000)));
  }

  static plainDateISO(): PlainDate {
    const d = new Date();
    return new PlainDate(d.getFullYear(), d.getMonth() + 1, d.getDate());
  }

  static plainTimeISO(): PlainTime {
    const d = new Date();
    return new PlainTime(d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds());
  }

  static plainDateTimeISO(): PlainDateTime {
    const d = new Date();
    return new PlainDateTime(d.getFullYear(), d.getMonth() + 1, d.getDate(),
      d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds());
  }

  /// The clock in a time zone, which is the system's own where none is given.
  static zonedDateTimeISO(timeZone?: string): ZonedDateTime {
    return Now.instant().toZonedDateTimeISO(timeZone ?? Now.timeZoneId());
  }

  /// The IANA name of the system time zone.
  ///
  /// `TZ` first, because that is what the process was told to use, and the
  /// link `/etc/localtime` points at otherwise, which is where every Unix
  /// keeps the answer. Neither is a database: this reads the *name* of the
  /// zone the C library is already using, and reading the rules out of the
  /// file beside it is what `ZonedDateTime` waits on.
  static timeZoneId(): string {
    const named = process.env["TZ"];
    if (named !== undefined && named !== "") {
      return named;
    }
    try {
      const link = readlinkSync("/etc/localtime");
      const at = link.indexOf(ZONEINFO);
      if (at >= 0) {
        return link.slice(at + ZONEINFO.length);
      }
    } catch {
      // No link, which is what a container with a copied file has. UTC is
      // then the honest answer rather than a guess at which zone it holds.
    }
    return "UTC";
  }
}
