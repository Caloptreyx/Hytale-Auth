import { axiosInstance } from '@/api/axios.ts';

export const PACKAGE = 'dev.caloptreyx.hytaleauth';
const ADMIN_BASE = `/api/admin/extensions/${PACKAGE}`;

export interface HytaleSettings {
  access_token: string;
  refresh_token: string;
  profile_uuid: string;
  censored: boolean;
}

export interface HytaleSettingsUpdate {
  access_token: string;
  refresh_token: string;
  profile_uuid: string;
}

export interface DeviceAuth {
  device_code: string;
  user_code: string;
  verification_uri: string;
  verification_uri_complete: string | null;
  expires_in: number;
  interval: number;
}

export type PollResponse =
  | { status: 'pending'; slow_down: boolean }
  | { status: 'expired' }
  | { status: 'denied' }
  | { status: 'failed'; message: string }
  | { status: 'linked'; settings: HytaleSettings };

export async function getSettings(): Promise<HytaleSettings> {
  return (await axiosInstance.get(`${ADMIN_BASE}/settings`)).data.settings;
}

export async function updateSettings(data: HytaleSettingsUpdate): Promise<HytaleSettings> {
  return (await axiosInstance.put(`${ADMIN_BASE}/settings`, data)).data.settings;
}

export async function startLink(): Promise<DeviceAuth> {
  return (await axiosInstance.post(`${ADMIN_BASE}/link`)).data;
}

export async function pollLink(deviceCode: string): Promise<PollResponse> {
  return (await axiosInstance.post(`${ADMIN_BASE}/link/poll`, { device_code: deviceCode })).data;
}
