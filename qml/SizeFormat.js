.pragma library

// File sizes as Settings → Interface → Filesize format describes them.
// Modes: 0 bytes, 1 IEC binary prefixes (KiB), 2 binary prefixes with SI symbols (KB = 1024),
// 3 decimal prefixes with SI symbols (KB = 1000). Sizes arrive as decimal strings, since
// they can exceed JavaScript's exact integer range.

const iecUnits = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
const siUnits = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];

// Groups a string of digits with the locale's separator.
function group(digits, separator) {
    let result = "";
    for (let i = 0; i < digits.length; ++i) {
        if (i > 0 && (digits.length - i) % 3 === 0) result += separator;
        result += digits[i];
    }
    return result;
}

function number(value, decimals, options, locale) {
    const fixed = value.toFixed(decimals);
    const [whole, fraction] = fixed.split(".");
    const separator = options.thousandsSeparator ? locale.groupSeparator : "";
    return group(whole, separator) + (fraction ? locale.decimalPoint + fraction : "");
}

// `withUnit` adds " B" in bytes mode too, for sentences such as totals and progress.
function format(size, options, locale, withUnit) {
    const digits = String(size ?? "").replace(/^0+(?=\d)/, "");
    if (!/^\d+$/.test(digits)) return String(size ?? "");
    const mode = options.mode;
    if (mode < 1 || mode > 3) {
        const text = group(digits, options.thousandsSeparator ? locale.groupSeparator : "");
        return withUnit ? text + " B" : text;
    }
    const base = mode === 3 ? 1000 : 1024;
    const units = mode === 1 ? iecUnits : siUnits;
    let value = Number(digits);
    let unit = 0;
    while (value >= base && unit < units.length - 1) {
        value /= base;
        ++unit;
    }
    if (unit === 0) return digits + " B";
    const decimals = Math.max(0, Math.min(3, options.decimals));
    // Rounding can reach the next unit, such as 1023.96 KiB with one decimal place.
    if (Number(value.toFixed(decimals)) >= base && unit < units.length - 1) {
        value /= base;
        ++unit;
    }
    return number(value, decimals, options, locale) + " " + units[unit];
}

// Transfer speeds: bytes mode falls back to IEC prefixes, as FileZilla does.
function speed(bytesPerSecond, options, locale) {
    const rate = Math.round(bytesPerSecond);
    const mode = options.mode >= 1 && options.mode <= 3 ? options.mode : 1;
    return format(String(rate), { mode: mode, thousandsSeparator: options.thousandsSeparator, decimals: options.decimals },
                  locale, true) + "/s";
}
