const whole = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0 });

/** `0:07`, `12:34` or `1:02:05`. */
export function duration(seconds: number): string {
  const all = Math.max(0, Math.floor(seconds));
  const two = (n: number) => String(n).padStart(2, '0');
  const hours = Math.floor(all / 3600);
  const minutes = Math.floor(all / 60) % 60;
  return hours > 0 ? `${hours}:${two(minutes)}:${two(all % 60)}` : `${minutes}:${two(all % 60)}`;
}

/** `9,870`, or `9,870 areas` when given what is counted. */
export function count(n: number, noun?: string): string {
  const text = whole.format(n);
  return noun === undefined ? text : `${text} ${noun}${n === 1 ? '' : 's'}`;
}

export function fileSize(bytes: number): string {
  const units = ['KB', 'MB', 'GB'];
  if (bytes < 1024) return `${bytes} bytes`;
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value < 10 ? Number(value.toFixed(1)) : Math.round(value)} ${units[unit]}`;
}

/** Cuts the middle out of `text` so that it is at most `max` characters. */
export function middleTruncate(text: string, max: number): string {
  if (text.length <= max) return text;
  const kept = Math.max(0, max - 1);
  const end = Math.floor(kept / 2);
  return `${text.slice(0, kept - end)}…${end > 0 ? text.slice(-end) : ''}`;
}

/** The longest middle-truncated `text` that is at most `width` wide. */
export function fitMiddle(text: string, width: number, measure: (text: string) => number): string {
  if (measure(text) <= width) return text;
  let fits = 1;
  let tooLong = text.length;
  while (tooLong - fits > 1) {
    const middle = Math.floor((fits + tooLong) / 2);
    if (measure(middleTruncate(text, middle)) <= width) fits = middle;
    else tooLong = middle;
  }
  return middleTruncate(text, fits);
}

const lastSlash = (path: string) => Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));

export const folderOf = (path: string) => path.slice(0, Math.max(0, lastSlash(path)));
export const fileNameOf = (path: string) => path.slice(lastSlash(path) + 1);
