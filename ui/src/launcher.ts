import { mount } from 'svelte';
import './fonts';
import './app.css';
import Launcher from './Launcher.svelte';

const app = mount(Launcher, { target: document.getElementById('app')! });

export default app;
