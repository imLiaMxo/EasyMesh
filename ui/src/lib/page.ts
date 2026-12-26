// What the web view would do by itself, and the window must not.

type Key = Pick<KeyboardEvent, 'key' | 'code' | 'ctrlKey' | 'altKey' | 'metaKey'>;

/** Whether a key loads the page again, which would lose sight of the work that runs. */
export function isReloadKey({ key, code, ctrlKey, altKey, metaKey }: Key): boolean {
  if (key === 'F5' || key === 'BrowserRefresh') return true;
  // By its place too, as other alphabets have another letter there.
  return ctrlKey && !altKey && !metaKey && (key.toLowerCase() === 'r' || code === 'KeyR');
}

const NOT_TEXT = ['checkbox', 'radio', 'button'];

/** Whether text can be edited there, so that the web view's menu, with Paste, is of use. */
export function takesText(target: EventTarget | null): boolean {
  const { tagName, type } = (target ?? {}) as Partial<HTMLInputElement>;
  return tagName === 'TEXTAREA' || (tagName === 'INPUT' && !NOT_TEXT.includes(type ?? ''));
}
