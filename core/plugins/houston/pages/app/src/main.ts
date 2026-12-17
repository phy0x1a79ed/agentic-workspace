import { mount } from 'svelte';
import './app.css';
import './shell/shell.css';
import App from './shell/App.svelte';

mount(App, { target: document.getElementById('app')! });
