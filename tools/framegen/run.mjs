// Runs the production fragment shaders through WebGL2/ANGLE. Only the external
// decoder samplers are adapted to ordinary RGB textures for synthetic fixtures.
// Usage: node tools/framegen/run.mjs [report.json]; CHROME_BIN selects a browser.
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const shaderDir = path.join(root, 'crates/rp-media/src/android/shaders');
const sources = Object.fromEntries(fs.readdirSync(shaderDir).map(name => [name, fs.readFileSync(path.join(shaderDir,name),'utf8')]));
const motion = fs.readFileSync(path.join(root,'crates/rp-media/src/motion.rs'),'utf8');
let header = '#version 300 es\n';
for (const name of ['COARSE_RADIUS','PENALTY','EXACT','FLOW_SCALE','FLOW_ZERO','STILL_LO','STILL_HI','APART_LO','APART_HI','UNLIKE_LO','UNLIKE_HI']) {
    const expression = motion.match(new RegExp(`pub const ${name}: [^=]+ = ([^;]+);`))[1];
    if (!/^[\d. /+-]+$/.test(expression)) throw Error(`Unrecognized constant ${name}`);
    const value = Function(`return (${expression})`)();
    header += `#define ${name} ${Number.isInteger(value) ? value.toFixed(1) : value}\n`;
}
const dir = path.join(root,'target/framegen-test');
fs.mkdirSync(dir,{recursive:true});
const fixture = fs.readFileSync(path.join(root,'tools/framegen/synthetic.js'),'utf8');
const html = `<body><pre id="result">pending</pre><script>const sources=${JSON.stringify(sources)};const header=${JSON.stringify(header)};${fixture}</script>`;
const file = path.join(dir,'test.html');
fs.writeFileSync(file,html);
const browser = process.env.CHROME_BIN || (process.platform === 'win32' ? 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe' : '/usr/bin/google-chrome');
const report = process.argv[2] || path.join(dir,'report.json');
if(fs.existsSync(report))fs.unlinkSync(report);
const child = spawnSync(browser, ['--headless','--no-sandbox','--disable-dev-shm-usage','--use-angle=swiftshader','--enable-unsafe-swiftshader',
    `--user-data-dir=${path.join(dir,'browser-profile')}`, '--dump-dom', pathToFileURL(file).href], {encoding:'utf8',timeout:300000,maxBuffer:16*1024*1024,windowsHide:true});
if (child.error) throw child.error;
const match = child.stdout.match(/<pre id="result">([\s\S]*?)<\/pre>/);
if (!match || match[1] === 'pending') throw Error(`Browser did not return results: ${child.stderr}`);
const result = JSON.parse(match[1].replaceAll('&amp;','&').replaceAll('&lt;','<').replaceAll('&gt;','>'));
fs.writeFileSync(report,JSON.stringify(result,null,2)+'\n');
console.log(JSON.stringify(result,null,2));
if (result.error || result.failures.length) process.exitCode = 1;
