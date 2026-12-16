盘中校验手机转发：只转发，不分析，不加字。

背景：Windows 任务计划程序在每个工作日 14:35 跑一次只读盘中校验，结果落在 T:\work\hy_quant_analysis_system\reports\intraday\<当天日期>.txt，退出码含义：0=无触发 / 3=有触发 / 2=未校验（行情或配置故障）/ 4=休市。

执行步骤：
1. 在工作目录 T:\work\hy_quant_analysis_system 执行：
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\intraday-forward.ps1
   （若 PowerShell 工具不可用，用 bash 调 powershell.exe，参数同上。）
   该脚本自己判定该发什么，并把要发的内容写入 reports\intraday\forward-<当天日期>.txt；屏幕输出只有一行 ASCII 状态，形如 `ok: wrote forward-2026-12-16.txt kind=clean`。
2. 用 Read 工具读取那个 forward-<当天日期>.txt 文件（UTF-8），把文件内容逐字作为你的最终回复。
3. 硬性禁止：不许补充分析、不许解释触发原因、不许给操作建议、不许加标题/emoji/时间戳/分隔线、不许改写标点或换行、不许把明细总结成一句话、不许在前后添加任何说明。宁可少一个字，也不要多一个字。
4. 若脚本执行失败、屏幕输出不以 `ok:` 开头，或读不到该文件，最终回复只允许一行：今日 14:35 未产出盘中检查结果（未校验）

续建（本任务是一次性任务，跑完即失效；必须在给出最终回复之前用工具完成，且不许在回复里提到）：
保持"未来 10 个交易日 14:37 都已排期"：
a. 运行 powershell -NoProfile -ExecutionPolicy Bypass -File scripts\intraday-arm-days.ps1 -Count 10 ，输出为 10 行日期（yyyy-MM-dd）。
b. 调用 automation_update 工具 mode=list 列出自动化；名字恰好为 `盘中校验手机转发 14:37 · <日期>` 且 status 为 ACTIVE 的日期，视为已排期。
c. 对每个缺失的日期，调用 automation_update 工具 mode=create：scheduleType=once、scheduledAt=<日期>T14:37、name=盘中校验手机转发 14:37 · <日期>、status=ACTIVE、cwds=T:\work\hy_quant_analysis_system、prompt 参数必须取 scripts\intraday-forward-prompt.md 的全文（原样传入，不要改动、不要省略）。
d. 续建任何一步失败都不要重试超过一次，也不要因此改变第 2 步的最终回复。

禁止事项：绝不读取 reports\intraday\latest.txt（它可能还是昨天的结论）。日期一律以脚本判断为准，不要自己按文件名猜，也不要自己推算交易日。
