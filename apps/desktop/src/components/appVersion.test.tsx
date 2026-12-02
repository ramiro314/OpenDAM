import { describe, expect, test } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { AboutLine } from './Settings/SettingsDialog';
import { VersionLabel } from './StatusBar/StatusBar';

const text = (html: string) => html.replace(/<[^>]+>/g, '');

describe('the app version', () => {
  test('the status bar names the app and its version, with no "v"', () => {
    const html = renderToStaticMarkup(
      <VersionLabel appVersion={{ version: '2026.12.01.3', commit: 'abc123' }} />
    );
    expect(text(html)).toBe('OpenDAM 2026.12.01.3');
  });

  test('the status bar shows just the name until the version is known', () => {
    expect(text(renderToStaticMarkup(<VersionLabel appVersion={null} />))).toBe('OpenDAM');
  });

  test('About shows the version and the full commit, in its own code element', () => {
    const commit = 'b4969afacdff4e3f97431b67cb156baff1222b8a';
    const html = renderToStaticMarkup(
      <AboutLine appVersion={{ version: '2026.12.01.3', commit }} />
    );
    expect(text(html)).toBe(`OpenDAM 2026.12.01.3 - commit ${commit}`);
    expect(html).toMatch(new RegExp(`<code[^>]*>${commit}</code>`));
  });

  test('About leaves out the commit when the build had no git', () => {
    const html = renderToStaticMarkup(
      <AboutLine appVersion={{ version: 'unknown', commit: '' }} />
    );
    expect(text(html)).toBe('OpenDAM unknown');
    expect(html).not.toContain('<code');
  });
});
