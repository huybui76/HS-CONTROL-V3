// Entry point for the monitor window. Named `monitor-entry` rather than
// `monitor` for the same reason as `mini-entry.tsx`: case-insensitive filesystems
// would otherwise collide with a component of a similar name.
import React from 'react';
import { createRoot } from 'react-dom/client';
import MonitorMini from './MonitorMini';
import './styles.css';
import './webviewContextMenu';

createRoot(document.getElementById('root')!).render(
  <React.StrictMode><MonitorMini /></React.StrictMode>
);
