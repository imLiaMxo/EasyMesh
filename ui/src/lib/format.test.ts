import { describe, expect, it } from 'vitest';
import { count, duration, fileSize, fitMiddle, folderOf, middleTruncate } from './format';

describe('duration', () => {
  it.each([
    [0, '0:00'],
    [7.9, '0:07'],
    [38, '0:38'],
    [60, '1:00'],
    [754, '12:34'],
    [3725, '1:02:05'],
    [-1, '0:00'],
  ])('%s seconds is %s', (seconds, text) => expect(duration(seconds)).toBe(text));
});

describe('count', () => {
  it('separates thousands', () => {
    expect(count(0)).toBe('0');
    expect(count(9870)).toBe('9,870');
    expect(count(1234567)).toBe('1,234,567');
  });
  it('adds a noun in the right number', () => {
    expect(count(1, 'area')).toBe('1 area');
    expect(count(3412, 'area')).toBe('3,412 areas');
    expect(count(0, 'ladder')).toBe('0 ladders');
  });
});

describe('fileSize', () => {
  it.each([
    [512, '512 bytes'],
    [2048, '2 KB'],
    [48_234_496, '46 MB'],
    [1_610_612_736, '1.5 GB'],
  ])('%s is %s', (bytes, text) => expect(fileSize(bytes)).toBe(text));
});

describe('middle truncation', () => {
  const path = 'D:\\SteamLibrary\\steamapps\\common\\GarrysMod';

  it('leaves short text alone', () => expect(middleTruncate(path, 100)).toBe(path));
  it('keeps both ends and the asked length', () => {
    const short = middleTruncate(path, 21);
    expect(short).toHaveLength(21);
    expect(short).toBe('D:\\SteamLi…\\GarrysMod');
  });
  it('survives tiny lengths', () => {
    expect(middleTruncate(path, 1)).toBe('…');
    expect(middleTruncate(path, 0)).toBe('…');
  });
  it('finds the longest text that fits a width', () => {
    const tenEach = (text: string) => text.length * 10;
    expect(fitMiddle(path, 1000, tenEach)).toBe(path);
    expect(fitMiddle(path, 215, tenEach)).toHaveLength(21);
    expect(fitMiddle(path, 0, tenEach)).toBe('…');
  });
});

describe('folderOf', () => {
  it('takes either kind of slash', () => {
    expect(folderOf('D:\\a\\b.nav')).toBe('D:\\a');
    expect(folderOf('/a/b.nav')).toBe('/a');
  });
});
