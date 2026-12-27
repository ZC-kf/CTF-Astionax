use super::*;
use rust_xlsxwriter::{Format, Workbook};
use serde_json::{Value, json};

fn money(v: &Value, field: &str) -> String {
    let vals = v[field]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, n)| {
            super::usage::display_amount(v, field, k, n).map(|s| format!("{k} {s}"))
        })
        .collect::<Vec<_>>();
    if vals.is_empty() {
        "未知".to_owned()
    } else {
        vals.join(" / ")
    }
}
fn usage_rows(v: &Value) -> Result<Vec<Vec<String>>> {
    let mut table = vec![
        [
            "服务商",
            "账户别名",
            "模型",
            "题号",
            "请求数",
            "Token",
            "实付（原币）",
            "估算（原币）",
            "费用未知次数",
        ]
        .map(str::to_string)
        .to_vec(),
    ];
    let parts = v["token_parts"].is_object();
    if parts {
        table[0].extend(
            [
                "分项覆盖请求",
                "普通输入",
                "普通输出",
                "缓存读取",
                "缓存写入",
                "推理",
            ]
            .map(str::to_string),
        );
    }
    let prices = v["price_versions"].is_object();
    if prices {
        table[0].push("估算价格版本及次数".into())
    }
    let profiles = v["profile_revision"].is_u64();
    if profiles {
        table[0].extend(["当前接口别名", "当前钱包", "当前关联状态"].map(str::to_owned));
    }
    for item in v["breakdown"].as_array().ok_or("缺少按模型明细")? {
        let mut fields = Vec::new();
        for name in ["provider", "account", "model", "task"] {
            fields.push(item[name].as_str().ok_or("明细缺少来源")?.to_owned());
        }
        let x = &item["totals"];
        fields.extend([
            x["requests"].to_string(),
            x["tokens"].to_string(),
            money(x, "actual_micros"),
            money(x, "estimated_micros"),
            x["unknown_cost"].to_string(),
        ]);
        if parts {
            let p = &x["token_parts"];
            fields.push(p["requests"].as_u64().unwrap_or_default().to_string());
            for key in ["input", "output", "cache_read", "cache_write", "reasoning"] {
                fields.push(p[key].as_u64().map_or("未知".into(), |n| n.to_string()));
            }
        }
        if prices {
            fields.push(
                x["price_versions"]
                    .as_object()
                    .map(|m| {
                        m.iter()
                            .map(|(k, n)| format!("{k} × {n}"))
                            .collect::<Vec<_>>()
                            .join(" / ")
                    })
                    .unwrap_or_else(|| "—".into()),
            );
        }
        if profiles {
            let link = &item["link"];
            let aliases = link["aliases"]
                .as_array()
                .ok_or("缺少接口关联")?
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(" / ");
            let state = match link["state"].as_str() {
                Some("linked") => "已关联",
                Some("ambiguous") => "多个钱包待核对",
                Some("unbound") => "缺少钱包关联",
                _ => "未匹配",
            };
            fields.extend([
                aliases,
                link["wallet"].as_str().unwrap_or("—").to_string(),
                state.to_string(),
            ]);
        }
        table.push(fields);
    }
    Ok(table)
}
fn rows(v: &Value) -> Result<Vec<Vec<String>>> {
    let mut table = vec![
        [
            "范围",
            "编号",
            "请求数",
            "Token",
            "实付（原币）",
            "估算（原币）",
            "费用未知次数",
            "未对账原件",
            "冲突数（不计入合计）",
        ]
        .map(str::to_string)
        .to_vec(),
    ];
    let mut row = |scope: &str, id: &str, x: &Value, conflicts: String| {
        table.push(vec![
            scope.into(),
            id.into(),
            x["requests"].to_string(),
            x["tokens"]
                .as_u64()
                .map_or("未知".into(), |n| n.to_string()),
            money(x, "actual_micros"),
            money(x, "estimated_micros"),
            x["unknown_cost"].to_string(),
            x["unstructured"].to_string(),
            conflicts,
        ]);
    };
    row(
        "本地已归属合计",
        v["contest"].as_str().ok_or("缺赛事编号")?,
        v,
        v["conflicts"]
            .as_array()
            .ok_or("缺冲突项")?
            .len()
            .to_string(),
    );
    for (t, u) in v["tasks"].as_object().ok_or("缺任务统计")? {
        row("题目", t, u, "见全场合计".into());
    }
    Ok(table)
}
fn csv(data: &[Vec<String>]) -> Vec<u8> {
    let mut s = String::from("\u{feff}");
    for row in data {
        for (i, cell) in row.iter().enumerate() {
            if i != 0 {
                s.push(',')
            }
            s.push('"');
            if cell.trim_start().starts_with(['+', '-', '=', '@']) {
                s.push('\'');
            }
            s.push_str(&cell.replace('"', "\"\""));
            s.push('"');
        }
        s.push_str("\r\n");
    }
    s.into_bytes()
}
fn statement_rows(v: &Value) -> Vec<Vec<String>> {
    let mut data = vec![
        [
            "账单编号",
            "版本",
            "来源",
            "服务商",
            "账户别名",
            "开始时间 ms（含）",
            "结束时间 ms（不含）",
            "币种",
            "汇总金额",
            "本地已匹配实付",
            "差额（不计入用量）",
            "状态",
            "账期重叠",
            "匹配请求",
            "缺时间",
            "时间不一致",
            "仅估算",
            "费用未知",
            "请求冲突",
            "全场未对账原件",
            "登记时间 ms",
        ]
        .map(str::to_owned)
        .to_vec(),
    ];
    for row in v["statements"].as_array().into_iter().flatten() {
        let s = &row["statement"];
        let get = |k: &str| s[k].as_str().unwrap_or("未知").to_owned();
        let status = match row["status"].as_str() {
            Some("matched") => "相符",
            Some("unallocated") => "未分摊",
            Some("excess") => "本地实付较高",
            Some("withdrawn") => "已撤回",
            _ => "待核对",
        };
        let mut cells = vec![
            get("id"),
            row["version"].to_string(),
            get("source"),
            get("provider"),
            get("account"),
            s["start_ms"].to_string(),
            s["end_ms"].to_string(),
            get("currency"),
            get("amount"),
            row["matched_amount"].as_str().unwrap_or("—").to_owned(),
            row["difference"].as_str().unwrap_or("—").to_owned(),
            status.to_owned(),
            if row["overlap"] == true { "是" } else { "否" }.to_owned(),
        ];
        cells.extend(
            [
                "matched_requests",
                "undated",
                "time_conflicts",
                "estimates",
                "unknown",
                "disputed",
                "unstructured",
                "saved_ms",
            ]
            .map(|k| row[k].to_string()),
        );
        data.push(cells)
    }
    data
}
enum BillKind {
    Totals,
    Models,
    Statements,
}
fn xlsx(
    data: &[Vec<String>],
    detail: &[Vec<String>],
    budgets: &[Value],
    windows: &[Value],
    statements: &[Vec<String>],
) -> Result<Vec<u8>> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("本地用量")?;
    let title = Format::new()
        .set_background_color(0x55258C)
        .set_font_color(0xffffff)
        .set_bold();
    let sum = Format::new().set_background_color(0xEFE8FA).set_bold();
    let normal = Format::new();
    for (i, width) in [22., 30., 13., 22., 35., 35., 19., 18., 27.]
        .iter()
        .enumerate()
    {
        sheet.set_column_width(i as u16, *width)?;
    }
    sheet.set_freeze_panes(2, 2)?;
    for (row, fields) in data.iter().enumerate() {
        let fmt = match row {
            0 => &title,
            1 => &sum,
            _ => &normal,
        };
        sheet.set_row_height(row as u32, 22)?;
        for (col, cell) in fields.iter().enumerate() {
            if matches!(col, 2 | 3 | 6 | 7 | 8)
                && cell.len() <= 15
                && let Ok(n) = cell.parse::<u64>()
            {
                sheet.write_number_with_format(row as u32, col as u16, n as f64, fmt)?;
            } else {
                sheet.write_string_with_format(row as u32, col as u16, cell, fmt)?;
            }
        }
    }
    sheet.autofilter(0, 0, (data.len() - 1) as u32, 8)?;
    let sheet = book.add_worksheet();
    sheet.set_name("按接口与模型")?;
    for (i, width) in [21., 22., 33., 20., 14., 21., 34., 34., 19.]
        .iter()
        .enumerate()
    {
        sheet.set_column_width(i as u16, *width)?;
    }
    let last_column = u16::try_from(detail[0].len() - 1)?;
    for column in 9..=last_column {
        sheet.set_column_width(column, 21.)?;
    }
    sheet.set_freeze_panes(1, 2)?;
    for (i, row) in detail.iter().enumerate() {
        sheet.set_row_height(i as u32, 22)?;
        for (j, cell) in row.iter().enumerate() {
            if i > 0
                && matches!(j, 4 | 5 | 8..)
                && !detail[0][j].starts_with("当前")
                && cell.len() <= 15
                && let Ok(n) = cell.parse::<u64>()
            {
                sheet.write_number(i as u32, j as u16, n as f64)?;
            } else {
                sheet.write_string_with_format(
                    i as u32,
                    j as u16,
                    cell,
                    if i == 0 { &title } else { &normal },
                )?;
            }
        }
    }
    if detail.len() > 1 {
        sheet.autofilter(0, 0, (detail.len() - 1) as u32, last_column)?;
    }
    if !budgets.is_empty() {
        let sheet = book.add_worksheet();
        sheet.set_name("本场预算")?;
        sheet.set_freeze_panes(1, 1)?;
        for (i, label) in [
            "币种",
            "本场预算",
            "已登记实付",
            "另计估算",
            "含估算结余（最低为零）",
            "本地进度",
            "全场数据缺口",
        ]
        .iter()
        .enumerate()
        {
            sheet.set_column_width(i as u16, if i == 0 { 10. } else { 30. })?;
            sheet.write_string_with_format(0, i as u16, *label, &title)?;
        }
        for (i, b) in budgets.iter().enumerate() {
            let status = match b["status"].as_str() {
                Some("reached") => "实付已达预算",
                Some("projected") => "含估算预计达预算",
                Some("below") => "已登记金额低于预算",
                _ => "无该币种记录",
            };
            let row = i as u32 + 1;
            for (j, field) in ["currency", "limit", "actual", "estimated", "remaining"]
                .iter()
                .enumerate()
            {
                sheet.write_string(row, j as u16, b[*field].as_str().unwrap_or("未登记"))?;
            }
            sheet.write_string(row, 5, status)?;
            sheet.write_string(
                row,
                6,
                if b["incomplete"] == true {
                    "有未知费用或未对账项"
                } else {
                    "仅据本地记录"
                },
            )?;
        }
    }
    if !windows.is_empty() {
        let sheet = book.add_worksheet();
        sheet.set_name("配额窗口")?;
        sheet.set_freeze_panes(1, 2)?;
        for (col, name) in [
            "钱包",
            "窗口",
            "单位",
            "剩余",
            "总量",
            "已用（按差值）",
            "观测时间 ms",
            "重置时间 ms",
            "有效截止 ms",
            "导出时状态",
            "低于 10%",
            "迟到记录数",
            "登记时间 ms",
        ]
        .iter()
        .enumerate()
        {
            sheet.set_column_width(col as u16, 24.)?;
            sheet.write_string_with_format(0, col as u16, *name, &title)?;
        }
        for (i, q) in windows.iter().enumerate() {
            let field = |k: &str| q[k].as_str().unwrap_or("未知");
            let string = |k: &str| {
                q[k].as_u64()
                    .map_or_else(|| "未知".to_owned(), |v| v.to_string())
            };
            let used = field("limit")
                .parse::<u64>()
                .ok()
                .and_then(|limit| limit.checked_sub(field("remaining").parse().ok()?))
                .map_or_else(|| "未知".to_owned(), |n| n.to_string());
            let status = match field("state") {
                "fresh" => "观测有效",
                "reset" => "已到重置时间",
                "expired" => "已过期",
                "future" => "时间异常",
                _ => "总量未知",
            };
            let low = match q["low"].as_bool() {
                Some(true) => "是",
                Some(false) => "否",
                None => "未知",
            };
            for (j, value) in [
                field("wallet"),
                field("window"),
                field("unit"),
                field("remaining"),
                field("limit"),
                &used,
                &string("observed_ms"),
                &string("reset_ms"),
                &string("expires_ms"),
                status,
                low,
                &string("late_count"),
                &string("saved_ms"),
            ]
            .iter()
            .enumerate()
            {
                sheet.write_string((i + 1) as u32, j as u16, *value)?;
            }
        }
    }
    if statements.len() > 1 {
        let sheet = book.add_worksheet();
        sheet.set_name("账期核对")?;
        sheet.set_freeze_panes(1, 2)?;
        for col in 0..statements[0].len() {
            sheet.set_column_width(col as u16, 24.)?;
        }
        for (i, row) in statements.iter().enumerate() {
            for (j, cell) in row.iter().enumerate() {
                sheet.write_string_with_format(
                    i as u32,
                    j as u16,
                    cell,
                    if i == 0 { &title } else { &normal },
                )?;
            }
        }
        sheet.autofilter(
            0,
            0,
            (statements.len() - 1) as u32,
            (statements[0].len() - 1) as u16,
        )?;
    }
    Ok(book.save_to_buffer()?)
}
impl Archive {
    pub fn bill_file(&self, c: &str, target: &Path) -> Result<Value> {
        self.write_bill(c, target, BillKind::Totals)
    }
    pub fn model_csv(&self, c: &str, target: &Path) -> Result<Value> {
        self.write_bill(c, target, BillKind::Models)
    }
    pub fn statement_csv(&self, c: &str, target: &Path) -> Result<Value> {
        self.write_bill(c, target, BillKind::Statements)
    }
    fn write_bill(&self, c: &str, target: &Path, kind: BillKind) -> Result<Value> {
        let dest = create_outside(&self.root, target)?;
        require(
            matches!(kind, BillKind::Totals) || dest.extension().is_some_and(|v| v == "csv"),
            "明细请选择 .csv 新文件",
        )?;
        let mut v = self.usage_summary(c)?;
        let at = now();
        v["as_of_ms"] = json!(at);
        let windows = ledger::quota_rows(&self.base(c), at)?;
        if !windows.is_empty() {
            v["quota_windows"] = json!(windows);
        }
        let bytes = match dest.extension().and_then(|e| e.to_str()) {
            Some("csv") if matches!(kind, BillKind::Statements) => csv(&statement_rows(&v)),
            Some("csv") if matches!(kind, BillKind::Models) => csv(&usage_rows(&v)?),
            Some("csv") => csv(&rows(&v)?),
            Some("xlsx") => xlsx(
                &rows(&v)?,
                &usage_rows(&v)?,
                v["budgets"].as_array().ok_or("预算列表缺失")?,
                &windows,
                &statement_rows(&v),
            )?,
            Some("json") => serde_json::to_vec_pretty(&v)?,
            _ => return Err("请选择 .csv、.xlsx 或 .json 新文件".into()),
        };
        let tmp = dest.with_file_name(format!(".bill-{}-{}.partial", std::process::id(), now()));
        write_new(&tmp, &bytes)?;
        let hash = digest(&bytes);
        check_file(&tmp, &hash, bytes.len() as u64)?;
        // No replace, even if another application claimed the destination after the dialog.
        fs::hard_link(&tmp, &dest)?;
        fs::remove_file(tmp)?;
        Ok(json!({"path":dest,"sha256":hash,"as_of_ms":v["as_of_ms"]}))
    }
}
