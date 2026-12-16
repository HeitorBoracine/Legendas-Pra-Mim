// src/main.tsx
// Ponto de entrada da interface.

import React from 'react';
import ReactDOM from 'react-dom/client';

import App from './App';
import './styles/globals.css';

// Menu de contexto do navegador não faz sentido num app desktop.
window.addEventListener('contextmenu', (e) => e.preventDefault());

ReactDOM.createRoot(document.getElementById('root') as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
