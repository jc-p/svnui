# 文档测试夹具

这两个文件是本轮用 Python 标准库 zipfile 从最小 OOXML 内容生成的本地测试数据，无外部文档内容。ZIP 条目时间固定为 2026-01-01。

- tiny.docx：正文两段，分别为 `中文 document`、`second paragraph`。
- tiny.xlsx：工作表名 `样例`，两列 `name` / `value`，第二行为 `中文` / 数字 `42`。

用于验证真实 ZIP/XML 文档解析与文件快照分流，不代表完整 Office 格式覆盖。
