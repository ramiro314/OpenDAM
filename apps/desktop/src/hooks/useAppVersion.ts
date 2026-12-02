import { useEffect, useState } from 'react';
import { api } from '../api';
import type { AppVersion } from '../types';

let cached: Promise<AppVersion> | null = null;

/** The app's version, asked of the backend once per session; null until it answers. */
export function useAppVersion(): AppVersion | null {
  const [version, setVersion] = useState<AppVersion | null>(null);
  useEffect(() => {
    let cancelled = false;
    cached ??= api.getAppVersion();
    cached
      .then((v) => {
        if (!cancelled) setVersion(v);
      })
      .catch(() => {
        cached = null;
      });
    return () => {
      cancelled = true;
    };
  }, []);
  return version;
}
