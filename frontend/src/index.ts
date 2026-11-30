import { faKey } from '@fortawesome/free-solid-svg-icons';
import { FontAwesomeIcon } from '@fortawesome/react-fontawesome';
import { createElement } from 'react';
import { Extension } from 'shared';
import SettingsPage from './pages/SettingsPage.tsx';

class DevCaloptreyxHytaleAuthExtension extends Extension {
  public cardIcon = createElement(FontAwesomeIcon, { icon: faKey });
  public cardConfigurationPage: React.FC | null = SettingsPage;
}

export default new DevCaloptreyxHytaleAuthExtension();
