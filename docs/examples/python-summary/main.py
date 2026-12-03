import argparse
import json
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("--period", type=int, default=7)
args = parser.parse_args()
print(f"Демонстрация: период {args.period} дней", flush=True)
Path("demo-result.json").write_text(json.dumps({"schema_version": 1, "text": "Вымышленная сводка готова", "metrics": {"completed": 42}, "table": {"columns": ["Команда", "Задачи"], "rows": [["Демо", 42]]}, "files": []}, ensure_ascii=False), encoding="utf-8")
