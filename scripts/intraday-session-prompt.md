盘中校验程序启动：只启动，不分析，不加字。

背景：本任务在每个交易日 14:00 用一次性自动化拉起常驻进程 `quant-cli intraday-session --at 14:30`（由 scripts\intraday-launch.ps1 以隐藏窗口启动后立即返回）。该进程自己在 14:30 触发只读盘中校验，把结果写入 T:\work\hy_quant_analysis_system\reports\intraday\<当天日期>.txt 和 session.log；14:37 另有一次性自动化负责手机转发。14:35 的 Windows 计划任务只作兜底：窗口内已有完整结论（exit 0 或 3）时不重跑。

执行步骤：
1. 在工作目录 T:\work\hy_quant_analysis_system 执行：
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\intraday-launch.ps1
   （若 PowerShell 工具不可用，用 bash 调 powershell.exe，参数同上。）
   屏幕输出一行 ASCII 状态，形如 `ok: launched pid=12345 at=14:30`（或 `holiday`）。
2. 最终回复只允许一行：
   - 输出以 `ok: launched` 开头：盘中校验程序已启动，14:30 自动校验
   - 输出为 `holiday`：今日休市，未启动盘中校验程序
   - 其他（失败）：14:00 未能启动盘中校验程序（未校验）
3. 硬性禁止：不许补充分析、不许解释、不许加标题/emoji/时间戳/分隔线、不许在前后添加任何说明。

续建（本任务是一次性任务，跑完即失效；必须在给出最终回复之前用工具完成，且不许在回复里提到）：
保持"今天及未来 10 个交易日 14:00 启动与 14:37 转发都已排期"：
a. 运行 powershell -NoProfile -ExecutionPolicy Bypass -File scripts\intraday-arm-days.ps1 -IncludeFrom -Count 10 ，输出为 10 行日期（yyyy-MM-dd），首行是今天。
b. 调用 automation_update 工具 mode=list 列出自动化。
c. 首行（今天）：只检查名为 `盘中校验手机转发 14:37 · <今天>` 且 status 为 ACTIVE 的自动化，缺失才创建（scheduleType=once、scheduledAt=<今天>T14:37:00、name=盘中校验手机转发 14:37 · <今天>、status=ACTIVE、cwds=T:\work\hy_quant_analysis_system、prompt 参数取 scripts\intraday-forward-prompt.md 的全文）。不要为今天创建 `盘中校验程序启动 14:00`——正在运行的本任务就是今天的启动任务。
d. 其余 9 个未来日期：对每个日期，
   - 缺少名为 `盘中校验程序启动 14:00 · <日期>` 且 status 为 ACTIVE 的自动化：调用 automation_update mode=create，scheduleType=once、scheduledAt=<日期>T14:00:00、name=盘中校验程序启动 14:00 · <日期>、status=ACTIVE、cwds=T:\work\hy_quant_analysis_system、prompt 参数取 scripts\intraday-session-prompt.md 的全文（原样传入，不要改动、不要省略）。
   - 缺少名为 `盘中校验手机转发 14:37 · <日期>` 且 status 为 ACTIVE 的自动化：同样创建，scheduledAt=<日期>T14:37:00、prompt 取 scripts\intraday-forward-prompt.md 的全文。
e. 续建任何一步失败都不要重试超过一次，也不要因此改变第 2 步的最终回复。

禁止事项：绝不读取 reports\intraday\latest.txt（它可能还是昨天的结论）。日期一律以脚本输出为准，不要自己按文件名猜，也不要自己推算交易日。
