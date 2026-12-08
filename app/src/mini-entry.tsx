// Entry point for the mini window. Kept in a differently-named file from the
// component because macOS's case-insensitive filesystem made `mini.tsx` and
// `Mini.tsx` the same path — the component silently overwrote this bootstrap.
import React from 'react';
import { createRoot } from 'react-dom/client';
import Mini from './Mini';
import './styles.css';
import './webviewContextMenu';

const el = document.getElementById('root');
if (el) el.setAttribute('data-mini-boot', '1');
createRoot(document.getElementById('root')!).render(
  <React.StrictMode><Mini /></React.StrictMode>
);
