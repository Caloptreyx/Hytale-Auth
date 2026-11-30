import { faArrowUpRightFromSquare, faKey, faLink, faTriangleExclamation } from '@fortawesome/free-solid-svg-icons';
import { FontAwesomeIcon } from '@fortawesome/react-fontawesome';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState } from 'react';
import { httpErrorToHuman } from '@/api/axios.ts';
import Button from '@/elements/buttons/Button.tsx';
import TitleCard from '@/elements/data-display/TitleCard.tsx';
import Alert from '@/elements/feedback/Alert.tsx';
import Spinner from '@/elements/feedback/Spinner.tsx';
import PasswordInput from '@/elements/input/PasswordInput.tsx';
import TextInput from '@/elements/input/TextInput.tsx';
import Group from '@/elements/layout/Group.tsx';
import Stack from '@/elements/layout/Stack.tsx';
import Anchor from '@/elements/typography/Anchor.tsx';
import Code from '@/elements/typography/Code.tsx';
import Text from '@/elements/typography/Text.tsx';
import { useAdminCan } from '@/plugins/usePermissions.ts';
import { useToast } from '@/providers/ToastProvider.tsx';
import {
  type DeviceAuth,
  getSettings,
  type HytaleSettings,
  type HytaleSettingsUpdate,
  PACKAGE,
  pollLink,
  startLink,
  updateSettings,
} from '../api.ts';

const settingsKey = [PACKAGE, 'settings'] as const;
const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function safeHytaleUrl(raw: string | null | undefined): string | null {
  if (!raw) return null;
  try {
    const parsed = new URL(raw);
    if (parsed.protocol === 'https:' && (parsed.hostname === 'hytale.com' || parsed.hostname.endsWith('.hytale.com'))) {
      return parsed.toString();
    }
  } catch {
    return null;
  }
  return null;
}

export default function SettingsPage() {
  const canManage = useAdminCan('extensions.manage');
  const { addToast } = useToast();
  const queryClient = useQueryClient();

  const query = useQuery({ queryKey: settingsKey, queryFn: getSettings });
  const [form, setForm] = useState<HytaleSettingsUpdate>({
    access_token: '',
    refresh_token: '',
    profile_uuid: '',
  });
  const [saving, setSaving] = useState(false);
  const [startingLink, setStartingLink] = useState(false);
  const [pendingAuth, setPendingAuth] = useState<DeviceAuth | null>(null);
  const pollTimerRef = useRef<number | null>(null);

  useEffect(() => {
    if (query.data) {
      setForm({
        access_token: query.data.access_token,
        refresh_token: query.data.refresh_token,
        profile_uuid: query.data.profile_uuid,
      });
    }
  }, [query.data]);

  useEffect(() => {
    return () => {
      if (pollTimerRef.current !== null) {
        window.clearTimeout(pollTimerRef.current);
      }
    };
  }, []);

  const stopPolling = () => {
    if (pollTimerRef.current !== null) {
      window.clearTimeout(pollTimerRef.current);
      pollTimerRef.current = null;
    }
    setPendingAuth(null);
  };

  useEffect(() => {
    if (!pendingAuth) return;

    let cancelled = false;
    let intervalMs = Math.max(pendingAuth.interval || 5, 2) * 1000;
    const deviceCode = pendingAuth.device_code;

    const tick = async () => {
      try {
        const result = await pollLink(deviceCode);
        if (cancelled) return;

        if (result.status === 'linked') {
          const next: HytaleSettings = result.settings;
          queryClient.setQueryData(settingsKey, next);
          setForm({
            access_token: next.access_token,
            refresh_token: next.refresh_token,
            profile_uuid: next.profile_uuid,
          });
          setPendingAuth(null);
          addToast('Hytale account linked and credentials saved.', 'success');
          return;
        }

        if (result.status === 'expired') {
          setPendingAuth(null);
          addToast('Hytale authorization code expired. Click "Link Hytale account" to try again.', 'error');
          return;
        }

        if (result.status === 'denied') {
          setPendingAuth(null);
          addToast('Hytale authorization was denied.', 'error');
          return;
        }

        if (result.status === 'failed') {
          setPendingAuth(null);
          addToast(result.message || 'Failed to complete Hytale account link.', 'error');
          return;
        }

        if (result.slow_down) {
          intervalMs += 5000;
        }
      } catch (error) {
        if (cancelled) return;
        setPendingAuth(null);
        addToast(httpErrorToHuman(error), 'error');
        return;
      }

      if (!cancelled) {
        pollTimerRef.current = window.setTimeout(tick, intervalMs);
      }
    };

    pollTimerRef.current = window.setTimeout(tick, intervalMs);

    return () => {
      cancelled = true;
      if (pollTimerRef.current !== null) {
        window.clearTimeout(pollTimerRef.current);
        pollTimerRef.current = null;
      }
    };
  }, [pendingAuth, addToast, queryClient]);

  const handleLink = async () => {
    setStartingLink(true);
    try {
      const auth = await startLink();
      setPendingAuth(auth);
      const url = safeHytaleUrl(auth.verification_uri_complete) ?? safeHytaleUrl(auth.verification_uri);
      if (url) {
        window.open(url, '_blank', 'noopener,noreferrer');
      }
    } catch (error) {
      addToast(httpErrorToHuman(error), 'error');
    } finally {
      setStartingLink(false);
    }
  };

  const trimmedProfile = form.profile_uuid.trim();
  const profileError =
    trimmedProfile.length > 0 && !UUID_PATTERN.test(trimmedProfile) ? 'Must be a valid UUID.' : undefined;

  const isDirty =
    !!query.data &&
    !query.data.censored &&
    (form.access_token !== query.data.access_token ||
      form.refresh_token !== query.data.refresh_token ||
      form.profile_uuid !== query.data.profile_uuid);

  const handleSave = async () => {
    if (profileError) return;
    setSaving(true);
    try {
      const saved = await updateSettings(form);
      queryClient.setQueryData(settingsKey, saved);
      setForm({
        access_token: saved.access_token,
        refresh_token: saved.refresh_token,
        profile_uuid: saved.profile_uuid,
      });
      addToast('Hytale credentials saved.', 'success');
    } catch (error) {
      addToast(httpErrorToHuman(error), 'error');
    } finally {
      setSaving(false);
    }
  };

  const verifyUrl =
    safeHytaleUrl(pendingAuth?.verification_uri_complete) ?? safeHytaleUrl(pendingAuth?.verification_uri);
  const censored = query.data?.censored ?? !canManage;

  return (
    <TitleCard title='Hytale Account' icon={<FontAwesomeIcon icon={faKey} />}>
      {query.isLoading ? (
        <Group justify='center' py='md'>
          <Spinner />
        </Group>
      ) : query.error ? (
        <Alert color='red'>{httpErrorToHuman(query.error)}</Alert>
      ) : (
        <Stack gap='md'>
          <div className='grid grid-cols-1 md:grid-cols-3 gap-4'>
            <PasswordInput
              label='Hytale Access Token'
              description='Used to create game sessions. Refreshed every 30 minutes and injected as HYTALE_TOKEN on servers whose egg has the hytale feature.'
              placeholder={censored ? 'censored' : 'Not set'}
              value={censored ? '' : form.access_token}
              onChange={(event) => setForm({ ...form, access_token: event.currentTarget.value })}
              disabled={!canManage || censored}
              styles={{ input: { fontFamily: 'var(--mantine-font-family-monospace)' } }}
            />
            <PasswordInput
              label='Hytale Refresh Token'
              description='Used to refresh the access token every 30 minutes. Updated automatically on each rotation.'
              placeholder={censored ? 'censored' : 'Not set'}
              value={censored ? '' : form.refresh_token}
              onChange={(event) => setForm({ ...form, refresh_token: event.currentTarget.value })}
              disabled={!canManage || censored}
              styles={{ input: { fontFamily: 'var(--mantine-font-family-monospace)' } }}
            />
            <TextInput
              label='Hytale Profile UUID'
              description='Game profile UUID owned by the linked account. Injected as HYTALE_PROFILE on servers whose egg has the hytale feature.'
              placeholder='00000000-0000-0000-0000-000000000000'
              value={form.profile_uuid}
              error={profileError}
              onChange={(event) => setForm({ ...form, profile_uuid: event.currentTarget.value })}
              disabled={!canManage || censored}
              styles={{ input: { fontFamily: 'var(--mantine-font-family-monospace)' } }}
            />
          </div>

          {pendingAuth ? (
            <Alert color='blue' title='Waiting for Hytale authorization'>
              <Stack gap='xs'>
                <Text size='sm'>
                  Authorize the connection in the Hytale tab that opened, then return here. This page will update
                  automatically once complete.
                </Text>
                <Group gap='sm' align='center' wrap='wrap'>
                  <Text size='sm'>
                    Code: <Code>{pendingAuth.user_code}</Code>
                  </Text>
                  {verifyUrl ? (
                    <Anchor href={verifyUrl} target='_blank' rel='noopener noreferrer' size='sm'>
                      Open Hytale verification page <FontAwesomeIcon icon={faArrowUpRightFromSquare} className='ml-1' />
                    </Anchor>
                  ) : null}
                  <Button variant='subtle' color='gray' size='xs' onClick={stopPolling}>
                    Cancel
                  </Button>
                </Group>
              </Stack>
            </Alert>
          ) : null}

          {canManage && !censored ? (
            <Group gap='sm'>
              <Button
                leftSection={<FontAwesomeIcon icon={faLink} />}
                loading={startingLink}
                disabled={pendingAuth !== null}
                onClick={handleLink}
              >
                Link Hytale account
              </Button>
              <Button
                variant='default'
                loading={saving}
                disabled={!isDirty || Boolean(profileError)}
                onClick={handleSave}
              >
                Save
              </Button>
            </Group>
          ) : null}

          <Alert color='yellow' icon={<FontAwesomeIcon icon={faTriangleExclamation} />}>
            <Text size='sm'>
              Only add the <Code>hytale</Code> egg feature to eggs using the provided Hytale Docker image and
              entrypoint, which unsets <Code>HYTALE_TOKEN</Code> and <Code>HYTALE_PROFILE</Code> before starting Java.
            </Text>
          </Alert>
        </Stack>
      )}
    </TitleCard>
  );
}
