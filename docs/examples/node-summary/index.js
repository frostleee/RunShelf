import fs from 'node:fs';
const period = Number(process.argv.find(arg => arg.startsWith('--period='))?.split('=')[1] ?? 7);
console.log(`Демонстрация: период ${period} дней, регион ${process.env.REGION ?? 'demo'}`);
fs.writeFileSync('demo-result.json', JSON.stringify({schema_version:1,text:'Вымышленная сводка готова',metrics:{completed:42},table:{columns:['Команда','Задачи'],rows:[['Демо',42]]},files:[]}, null, 2));
