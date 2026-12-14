.pragma library

// Dates and times as Settings → Interface → Date/time format describes them.
// Each part is 0 (the system's short format for the current language), 1 (ISO 8601)
// or 2 (a custom strftime-style pattern such as %Y-%m-%d).

const iso = { date: "%Y-%m-%d", time: "%H:%M" };

function pad(value, width) {
    return String(value).padStart(width, "0");
}

// The strftime codes FileZilla users are likely to know. Unknown codes stay as written.
function strftime(pattern, date, locale) {
    return pattern.replace(/%([a-zA-Z%])/g, (code, letter) => {
        const hours12 = date.getHours() % 12 || 12;
        switch (letter) {
        case "Y": return String(date.getFullYear());
        case "y": return pad(date.getFullYear() % 100, 2);
        case "m": return pad(date.getMonth() + 1, 2);
        case "d": return pad(date.getDate(), 2);
        case "e": return String(date.getDate()).padStart(2, " ");
        case "H": return pad(date.getHours(), 2);
        case "I": return pad(hours12, 2);
        case "M": return pad(date.getMinutes(), 2);
        case "S": return pad(date.getSeconds(), 2);
        case "p": return date.getHours() < 12 ? locale.amText : locale.pmText;
        case "b": return locale.monthName(date.getMonth(), 1);
        case "B": return locale.monthName(date.getMonth(), 0);
        case "a": return locale.dayName(date.getDay(), 1);
        case "A": return locale.dayName(date.getDay(), 0);
        case "j": {
            const start = new Date(date.getFullYear(), 0, 1);
            return pad(Math.round((new Date(date.getFullYear(), date.getMonth(), date.getDate()) - start) / 86400000) + 1, 3);
        }
        case "F": return strftime("%Y-%m-%d", date, locale);
        case "T": return strftime("%H:%M:%S", date, locale);
        case "R": return strftime("%H:%M", date, locale);
        case "D": return strftime("%m/%d/%y", date, locale);
        case "%": return "%";
        default: return code;
        }
    });
}

function part(date, mode, custom, systemFormat, isoPattern, locale) {
    if (mode === 1) return strftime(isoPattern, date, locale);
    if (mode === 2 && custom.trim()) return strftime(custom, date, locale);
    return date.toLocaleString(locale, systemFormat);
}

// `seconds` is a Unix time. `options` holds dateMode, dateCustom, timeMode and timeCustom.
function format(seconds, options, locale) {
    const date = new Date(Number(seconds) * 1000);
    if (isNaN(date.getTime())) return "";
    return part(date, options.dateMode, options.dateCustom, locale.dateFormat(1), iso.date, locale) + " "
         + part(date, options.timeMode, options.timeCustom, locale.timeFormat(1), iso.time, locale);
}
