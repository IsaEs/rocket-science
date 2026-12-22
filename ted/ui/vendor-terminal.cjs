const fs = require('node:fs');
const path = require('node:path');
const root = __dirname;
const target = path.join(root, '../desktop-assets/vendor');
fs.mkdirSync(target,{recursive:true});
for (const [src,dst] of [
  ['@xterm/xterm/lib/xterm.js','xterm.js'],
  ['@xterm/xterm/css/xterm.css','xterm.css'],
  ['@xterm/xterm/LICENSE','xterm.LICENSE'],
  ['@xterm/addon-fit/lib/addon-fit.js','addon-fit.js'],
  ['@xterm/addon-fit/LICENSE','addon-fit.LICENSE'],
]) fs.copyFileSync(path.join(root,'node_modules',src),path.join(target,dst));
