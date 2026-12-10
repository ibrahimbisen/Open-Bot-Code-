use crate::error::ConnError;
use codebot_catalog::skills::js_trim;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvLogin {
    pub website: String,
    pub username: String,
    pub password: String,
    pub notes: String,
    pub two_step_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCsv {
    pub logins: Vec<CsvLogin>,
    pub other_rows: usize,
}

const WEBSITE: &[&str] = &["url", "login_uri", "website", "uri", "web site"];
const USERNAME: &[&str] = &["username", "login_username", "user name", "login", "email"];
const PASSWORD: &[&str] = &["password", "login_password"];
const NOTES: &[&str] = &["notes", "note", "extra", "comments"];
const TWO_STEP_KEY: &[&str] = &["login_totp", "totp", "otpauth"];
const TYPE: &[&str] = &["type"];

fn invalid() -> ConnError {
    ConnError::text("error.vault.csvInvalid")
}

fn parse_rows(source: &str) -> Result<Vec<Vec<String>>, ConnError> {
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    let chars: Vec<char> = text.chars().collect();
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        if quoted {
            if c == '"' && chars.get(index + 1) == Some(&'"') {
                field.push('"');
                index += 1;
            } else if c == '"' {
                quoted = false;
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            quoted = true;
        } else if c == ',' {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.get(index + 1) == Some(&'\n') {
                index += 1;
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(c);
        }
        index += 1;
    }
    if quoted {
        return Err(invalid());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows.into_iter().filter(|cells| cells.iter().any(|cell| !js_trim(cell).is_empty())).collect())
}

fn cell(cells: &[String], index: Option<usize>) -> Option<&str> {
    index.and_then(|index| cells.get(index)).map(String::as_str)
}

pub fn parse_login_csv(source: &str) -> Result<ParsedCsv, ConnError> {
    let mut rows = parse_rows(source)?.into_iter();
    let header = rows.next().ok_or_else(invalid)?;
    let names: Vec<String> = header.iter().map(|name| js_trim(name).to_lowercase()).collect();
    let column = |choices: &[&str]| names.iter().position(|name| choices.contains(&name.as_str()));
    let (Some(website), Some(password)) = (column(WEBSITE), column(PASSWORD)) else {
        return Err(invalid());
    };
    let user_names: Vec<usize> =
        names.iter().enumerate().filter(|(_, name)| USERNAME.contains(&name.as_str())).map(|(index, _)| index).collect();
    let notes = column(NOTES);
    let two_step_key = column(TWO_STEP_KEY);
    let kind = column(TYPE);
    let mut logins = Vec::new();
    let mut other_rows = 0;
    for cells in rows {
        let row_kind = cell(&cells, kind).map(js_trim).unwrap_or("");
        if !row_kind.is_empty() && row_kind.to_lowercase() != "login" {
            other_rows += 1;
            continue;
        }
        let trimmed = |index: Option<usize>| cell(&cells, index).map(|value| js_trim(value).to_owned()).unwrap_or_default();
        logins.push(CsvLogin {
            website: trimmed(Some(website)),
            username: user_names
                .iter()
                .filter_map(|index| cells.get(*index).map(|value| js_trim(value)))
                .find(|value| !value.is_empty())
                .unwrap_or("")
                .to_owned(),
            password: cell(&cells, Some(password)).unwrap_or("").to_owned(),
            notes: trimmed(notes),
            two_step_key: trimmed(two_step_key),
        });
    }
    Ok(ParsedCsv { logins, other_rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_follow_the_typescript_parser() {
        let parsed = parse_login_csv("\u{feff}Name,URL,Username,Password,Notes,TOTP\r\nA,https://a.test,ann,\"p,\"\"w\"\"\",\" n \",\n\n,,,,,\nB,b.test,,x\n").unwrap();
        assert_eq!(parsed.other_rows, 0);
        assert_eq!(parsed.logins.len(), 2);
        assert_eq!(parsed.logins[0].password, "p,\"w\"");
        assert_eq!(parsed.logins[0].notes, "n");
        assert_eq!(parsed.logins[1].website, "b.test");
        assert_eq!(parsed.logins[1].notes, "");
    }

    #[test]
    fn other_kinds_are_counted_and_bad_files_refused() {
        let parsed = parse_login_csv("type,login_uri,login_password,login_username,email\nnote,,,,\nlogin,a.test,p,,e@x\n,b.test,q,u,\n").unwrap();
        assert_eq!(parsed.other_rows, 1);
        assert_eq!(parsed.logins[0].username, "e@x");
        assert_eq!(parsed.logins[1].username, "u");
        let csv_invalid = crate::text::text("error.vault.csvInvalid");
        assert_eq!(parse_login_csv("").unwrap_err().message, csv_invalid);
        assert_eq!(parse_login_csv("name,password\nx,y").unwrap_err().message, csv_invalid);
        assert_eq!(parse_login_csv("url,password\n\"x,y").unwrap_err().message, csv_invalid);
    }
}
