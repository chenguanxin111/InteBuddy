// 内置多格式文档读取工具：从内存字节流解析，不依赖外部 Python 环境。
// 支持 txt/md/csv（UTF-8 优先，GBK 回退）、xlsx/xls（calamine）、docx（zip + quick-xml）。

use std::io::{Cursor, Read, Write};

use serde::{Deserialize, Serialize};

/// 单文件大小上限 10MB
pub const MAX_FILE_SIZE: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedDocument {
    /// 规范化后的纯文本行（已去除空行与首尾空白）
    pub lines: Vec<String>,
    /// 供展示/抽取用的完整文本（行以 \n 连接）
    pub text: String,
    /// 解析出的表格行数（非表格格式为有效文本行数）
    pub row_count: usize,
}

impl ParsedDocument {
    fn from_lines(lines: Vec<String>) -> Self {
        let text = lines.join("\n");
        let row_count = lines.len();
        Self {
            lines,
            text,
            row_count,
        }
    }
}

/// 检查字节大小，超限返回错误
pub fn check_size(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_FILE_SIZE {
        Err(format!(
            "文件超过 10MB 上限（当前 {:.1}MB）",
            bytes.len() as f64 / 1024.0 / 1024.0
        ))
    } else {
        Ok(())
    }
}

/// 按文件名后缀从内存字节解析文档
pub fn parse_document(file_name: &str, bytes: &[u8]) -> Result<ParsedDocument, String> {
    check_size(bytes)?;
    let ext = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "txt" | "md" | "csv" => parse_text(bytes),
        "xlsx" | "xls" => parse_spreadsheet(bytes),
        "docx" => parse_docx(bytes),
        other => Err(format!("暂不支持的文件格式：.{other}")),
    }
}

/// 文本：先按 UTF-8 解码，失败则用 GBK（Windows 简体中文）
pub fn decode_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::GBK.decode(bytes);
            cow.into_owned()
        }
    }
}

/// txt/md/csv：解码后按行规范化，去除 BOM、空行与首尾空白
pub fn parse_text(bytes: &[u8]) -> Result<ParsedDocument, String> {
    let decoded = decode_text(bytes);
    let lines: Vec<String> = decoded
        .lines()
        .map(|line| line.trim_start_matches('\u{feff}').trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    Ok(ParsedDocument::from_lines(lines))
}

/// xlsx/xls：读取所有非空工作表，按行拼成制表符分隔文本，保留表头
pub fn parse_spreadsheet(bytes: &[u8]) -> Result<ParsedDocument, String> {
    let cursor = Cursor::new(bytes.to_vec());
    use calamine::Reader;
    let mut workbook =
        calamine::open_workbook_auto_from_rs(cursor).map_err(|e| format!("读取表格失败：{e}"))?;
    let sheet_names = workbook.sheet_names().to_vec();
    let sheet_count = sheet_names.len();
    let mut lines: Vec<String> = Vec::new();
    for name in sheet_names {
        let range = workbook
            .worksheet_range(&name)
            .map_err(|e| format!("读取工作表 {name} 失败：{e}"))?;
        if range.is_empty() {
            continue;
        }
        // 多工作表时加标题行，便于模型区分
        if sheet_count > 1 {
            lines.push(format!("[工作表] {name}"));
        }
        for row in range.rows() {
            let cells: Vec<String> = row
                .iter()
                .map(|cell| match cell {
                    calamine::Data::Empty => String::new(),
                    other => other.to_string().trim().to_string(),
                })
                .collect();
            // 跳过整行为空的行
            if cells.iter().all(|c| c.is_empty()) {
                continue;
            }
            lines.push(cells.join("\t"));
        }
    }
    if lines.is_empty() {
        return Err("表格中未找到任何非空数据".to_string());
    }
    Ok(ParsedDocument::from_lines(lines))
}

/// docx：解压内存 zip，读取 word/document.xml，用 quick-xml 提取所有段落与表格单元格文字
pub fn parse_docx(bytes: &[u8]) -> Result<ParsedDocument, String> {
    let cursor = Cursor::new(bytes.to_vec());
    let mut archive = zip::ZipArchive::new(cursor).map_err(|e| format!("打开 docx 失败：{e}"))?;
    let mut file = archive
        .by_name("word/document.xml")
        .map_err(|e| format!("docx 缺少 document.xml：{e}"))?;
    let mut xml = String::new();
    file.read_to_string(&mut xml)
        .map_err(|e| format!("读取 document.xml 失败：{e}"))?;
    Ok(ParsedDocument::from_lines(extract_docx_text(&xml)))
}

/// 从 OOXML document.xml 提取文本，按语义组织为「一行一条赛事」：
/// - 表格行 <w:tr>：把同一行内各单元格 <w:tc> 的文字用制表符拼接成一整行再输出，
///   避免把同一赛事的名称/级别/主办方拆成多行、分片时被撕裂。
/// - 非表格正文 <w:p>：每个段落照常输出为一行。
/// - <w:t> 为文本节点，<w:tab/> 转制表符，<w:br/> 在单元格内视为空格（不拆行）。
pub fn extract_docx_text(xml: &str) -> Vec<String> {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut lines: Vec<String> = Vec::new();

    // 表格状态
    let mut table_depth: usize = 0; // 当前是否在表格内（嵌套表格计数）
    let mut in_row = false; // 是否在 <w:tr> 内
    let mut row_cells: Vec<String> = Vec::new(); // 当前行的单元格文本
    let mut cell = String::new(); // 当前单元格/段落累积文本
    let mut in_text = false;

    fn flush_line(buf: &mut String, out: &mut Vec<String>) {
        let line = buf.trim().to_string();
        if !line.is_empty() {
            out.push(line);
        }
        buf.clear();
    }

    // 本地名工具
    fn local_name(e: &quick_xml::events::BytesStart<'_>) -> String {
        let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
        raw.rsplit(':').next().unwrap_or(&raw).to_string()
    }
    fn local_name_end(e: &quick_xml::events::BytesEnd<'_>) -> String {
        let raw = String::from_utf8_lossy(e.name().as_ref()).to_string();
        raw.rsplit(':').next().unwrap_or(&raw).to_string()
    }

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => match local_name(e).as_str() {
                "tbl" => table_depth += 1,
                "tr" => {
                    in_row = true;
                    row_cells.clear();
                }
                "tc" => cell.clear(),
                "t" => in_text = true,
                "tab" => cell.push('\t'),
                "br" | "cr" => cell.push(' '),
                _ => {}
            },
            Ok(Event::Empty(ref e)) => {
                match local_name(e).as_str() {
                    "t" => {} // 空文本节点
                    "tab" => cell.push('\t'),
                    "br" | "cr" => cell.push(' '),
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) => {
                match local_name_end(e).as_str() {
                    "t" => in_text = false,
                    "tc" => {
                        let text = cell.trim().to_string();
                        row_cells.push(text);
                        cell.clear();
                    }
                    "tr" => {
                        // 同一行单元格拼成一行输出；保留空单元格以维持列对齐
                        let line = row_cells.join("\t");
                        if !line.trim().is_empty() {
                            lines.push(line.trim_end().to_string());
                        }
                        row_cells.clear();
                        in_row = false;
                    }
                    "tbl" => {
                        table_depth = table_depth.saturating_sub(1);
                    }
                    "p" => {
                        // 仅非表格段落按行输出；表格内段落由 tc/tr 负责
                        if table_depth == 0 && !in_row {
                            flush_line(&mut cell, &mut lines);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(e)) => {
                if in_text {
                    cell.push_str(&e.unescape().unwrap_or_default());
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    flush_line(&mut cell, &mut lines);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_utf8_csv() {
        let csv = "名称,级别,主办方\n蓝桥杯,国家级,工信部\n挑战杯,国家级A类,共青团中央\n";
        let doc = parse_document("竞赛.csv", csv.as_bytes()).unwrap();
        assert_eq!(doc.lines.len(), 3);
        assert!(doc.lines[0].contains("名称"));
        assert!(doc.lines[2].contains("挑战杯"));
        assert_eq!(doc.row_count, 3);
    }

    #[test]
    fn parse_gbk_csv_fallback() {
        // 用 encoding_rs 将中文编码为 GBK，验证解码回退
        let text = "名称,级别\n数学建模,省级\n";
        let (gbk, _, _) = encoding_rs::GBK.encode(text);
        let doc = parse_document("名单.csv", &gbk).unwrap();
        assert_eq!(doc.lines.len(), 2);
        assert!(doc.lines[0].contains("名称"));
        assert!(doc.lines[1].contains("数学建模"));
    }

    #[test]
    fn parse_text_keeps_only_nonempty_lines() {
        let text = "第一行\n\n   \n第二行\n";
        let doc = parse_document("清单.md", text.as_bytes()).unwrap();
        assert_eq!(doc.lines, vec!["第一行", "第二行"]);
    }

    #[test]
    fn check_size_rejects_oversized() {
        let big = vec![0u8; MAX_FILE_SIZE + 1];
        assert!(check_size(&big).is_err());
    }

    #[test]
    fn extract_docx_paragraphs_and_cells() {
        let xml = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:body>
<w:p><w:r><w:t>竞赛名单</w:t></w:r></w:p>
<w:tbl><w:tr>
<w:tc><w:p><w:r><w:t>蓝桥杯</w:t></w:r></w:p></w:tc>
<w:tc><w:p><w:r><w:t>国家级</w:t></w:r></w:p></w:tc>
</w:tr></w:tbl>
</w:body></w:document>"#;
        let lines = extract_docx_text(xml);
        // 非表格段落单独一行；表格同一行单元格用制表符拼成完整一行
        assert_eq!(lines, vec!["竞赛名单", "蓝桥杯\t国家级"]);
    }

    #[test]
    fn extract_docx_keeps_table_row_together() {
        let xml = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:tbl>
<w:tr><w:tc><w:p><w:r><w:t>名称</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>级别</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>主办方</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>挑战杯</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>国家级A类</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>共青团中央</w:t></w:r></w:p></w:tc></w:tr>
</w:tbl>
<w:p><w:r><w:t>备注说明</w:t></w:r></w:p>
</w:body></w:document>"#;
        let lines = extract_docx_text(xml);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "名称\t级别\t主办方");
        assert_eq!(lines[1], "挑战杯\t国家级A类\t共青团中央");
        assert_eq!(lines[2], "备注说明");
    }

    #[test]
    fn parse_xlsx_from_memory_bytes() {
        // 用 zip 在内存中构造一个最小合法的 xlsx（单工作表、内联字符串）
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(Cursor::new(&mut buf));
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("[Content_Types].xml", options).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#).unwrap();
            zip.start_file("_rels/.rels", options).unwrap();
            zip.write_all(br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).unwrap();
            zip.start_file("xl/workbook.xml", options).unwrap();
            let workbook_xml = "<?xml version=\"1.0\"?><workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"竞赛\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>";
            zip.write_all(workbook_xml.as_bytes()).unwrap();
            zip.start_file("xl/_rels/workbook.xml.rels", options)
                .unwrap();
            zip.write_all(br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
            zip.start_file("xl/worksheets/sheet1.xml", options).unwrap();
            let sheet_xml = "<?xml version=\"1.0\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>名称</t></is></c><c r=\"B1\" t=\"inlineStr\"><is><t>级别</t></is></c></row><row r=\"2\"><c r=\"A2\" t=\"inlineStr\"><is><t>蓝桥杯</t></is></c><c r=\"B2\" t=\"inlineStr\"><is><t>国家级</t></is></c></row></sheetData></worksheet>";
            zip.write_all(sheet_xml.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let doc = parse_document("竞赛.xlsx", &buf).unwrap();
        assert!(
            doc.lines
                .iter()
                .any(|l| l.contains("名称") && l.contains("级别"))
        );
        assert!(
            doc.lines
                .iter()
                .any(|l| l.contains("蓝桥杯") && l.contains("国家级"))
        );
        assert!(doc.text.contains("蓝桥杯"));
    }

    #[test]
    fn parse_unsupported_extension_errors() {
        assert!(parse_document("a.pdf", b"dummy").is_err());
    }
}
