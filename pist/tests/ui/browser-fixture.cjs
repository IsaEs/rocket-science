// Shared synthetic browser fixture: only bundled Pist UI assets are served.
const { chromium } = require(process.env.PIST_PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const ui = path.resolve(__dirname, '../../ui');
module.exports = async function runFixture(fixture, test) {
  const binary = process.env.PIST_CHROMIUM_PATH || process.env.CHROME_BIN;
  const browser = await chromium.launch({headless:true,...(binary?{executablePath:binary}:{})});
  try {
    const page = await browser.newPage({viewport:{width:1200,height:760}});
    const errors=[];
    page.on('pageerror',e=>errors.push(e.message));
    const html=fs.readFileSync(path.join(ui,'index.html'),'utf8').replace('<script src="app.js"></script>',`<script>${fixture}</script><script src="app.js"></script><script>${test}</script>`);
    await page.route('**/*',async route=>{
      const url=new URL(route.request().url());
      if(url.hostname!=='pist.test')return route.abort();
      if(url.pathname==='/index.html')return route.fulfill({contentType:'text/html',body:html});
      const file=path.join(ui,url.pathname);
      if(!file.startsWith(ui+path.sep)||!fs.existsSync(file)||!fs.statSync(file).isFile())return route.abort();
      const contentType=file.endsWith('.js')?'text/javascript':file.endsWith('.css')?'text/css':'text/plain';
      return route.fulfill({contentType,body:fs.readFileSync(file)});
    });
    await page.goto('http://pist.test/index.html');
    await page.waitForFunction(()=>document.body.dataset.testResult,{},{timeout:15000});
    const result=await page.evaluate(()=>({...document.body.dataset}));
    assert.equal(result.testResult,'PASS',result.testError||errors.join('; '));
    assert.deepEqual(errors,[]);
  } finally {await browser.close();}
};
