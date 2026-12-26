import { describe, expect, it } from 'vitest';
import { isReloadKey, takesText } from './page';

const press = (key: string, held: Partial<Record<'ctrlKey' | 'shiftKey' | 'altKey' | 'metaKey', boolean>> = {}, code = '') => ({
  key, code, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, ...held,
});

describe('the keys that reload a page', () => {
  it.each([
    press('F5'),
    press('F5', { ctrlKey: true }),
    press('F5', { shiftKey: true }),
    press('BrowserRefresh'),
    press('r', { ctrlKey: true }),
    press('R', { ctrlKey: true, shiftKey: true }),
    press('R', { ctrlKey: true }),
    // The same key of a Russian keyboard.
    press('к', { ctrlKey: true }, 'KeyR'),
  ])('are found: %j', (event) => expect(isReloadKey(event)).toBe(true));

  it.each([press('r'), press('R', { shiftKey: true }), press('F4', { altKey: true }), press('c', { ctrlKey: true }), press('r', { ctrlKey: true, altKey: true })])(
    'are no others: %j',
    (event) => expect(isReloadKey(event)).toBe(false),
  );
});

describe('where the menu of the page is of use', () => {
  it.each([
    ['INPUT', 'search', true],
    ['INPUT', 'text', true],
    ['TEXTAREA', undefined, true],
    ['INPUT', 'checkbox', false],
    ['INPUT', 'radio', false],
    ['BUTTON', 'button', false],
    ['DIV', undefined, false],
  ])('%s %s: %s', (tagName, type, expected) => expect(takesText({ tagName, type } as unknown as EventTarget)).toBe(expected));
  it('is not without an element', () => expect(takesText(null)).toBe(false));
});
