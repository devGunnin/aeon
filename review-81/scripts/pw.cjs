const P=process.env.HOME+'/.npm/_npx/e41f203b7505f1fb/node_modules/playwright-core'; const {chromium}=require(P); const fs=require('fs');
const root=process.env.HOME+'/.cache/ms-playwright/chromium_headless_shell-1255/'; const d=fs.readdirSync(root).find(x=>x.startsWith('chrome'));
exports.launch=()=>chromium.launch({executablePath:root+d+'/chrome-headless-shell'});
