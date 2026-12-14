'use strict';
const systemLight=matchMedia('(prefers-color-scheme: light)');
const savedTheme=localStorage.getItem('theme');
document.documentElement.classList.toggle('dark',savedTheme?savedTheme==='dark':!systemLight.matches);
