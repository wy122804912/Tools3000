//! Conversion engine. Only send_curl performs I/O and it requires an explicit send action.
use std::ops::Range;

use serde::{Deserialize, Serialize};

pub mod backend_convert;
pub mod clip_detect;
mod codec;
pub mod cron;
mod curl;
pub mod curl_env;
pub use curl::{http_output, send_curl, HttpResponse, PendingRequest};
mod credentials;
pub mod diff;
pub mod env_mgr;
pub mod hosts;
mod qr;
pub mod regex_tool;
pub use credentials::Password;
mod delimiter;
pub mod sets;
pub mod table;
pub use delimiter::{JoinWith, SplitBy};
mod json;
mod math;
mod statistics;
pub use statistics::Statistics;
mod picture;

pub const MAX_INPUT_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_BASE64_BYTES: usize = MAX_INPUT_BYTES.div_ceil(3) * 4;
pub use picture::mime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    #[default]
    Json,
    Diff,
    Curl,
    Cron,
    Regex,
    BackendConvert,
    Hosts,
    Env,
    Text,
    Time,
    Image,
    Password,
    Calculator,
    Statistics,
    Delimiter,
    Sets,
    Table,
    Token,
    Qr,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoding {
    #[default]
    Plain,
    Unicode,
    Hex,
    Url,
    Base64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    #[default]
    Auto,
    Seconds,
    Millis,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub tool: Tool,
    pub pretty: bool,
    pub indent: u8,
    pub from: Encoding,
    pub to: Encoding,
    pub time_unit: Unit,
    pub utc: bool,
    pub image_encode: bool,
    pub qr_generate: bool,
    pub list: sets::ListOptions,
    pub split_by: SplitBy,
    pub join_with: JoinWith,
    pub auto_detect_clipboard: bool,
    #[serde(skip)]
    pub password: Password,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            tool: Tool::Json,
            pretty: true,
            indent: 2,
            from: Encoding::Plain,
            to: Encoding::Unicode,
            time_unit: Unit::Auto,
            utc: false,
            image_encode: true,
            qr_generate: true,
            list: Default::default(),
            split_by: Default::default(),
            join_with: Default::default(),
            auto_detect_clipboard: true,
            password: Password::default(),
        }
    }
}

impl Options {
    pub fn list_tool(self) -> bool {
        matches!(self.tool, Tool::Delimiter | Tool::Sets)
    }
    pub fn live(self) -> bool {
        matches!(self.tool, Tool::Calculator | Tool::Statistics)
    }
    pub fn image_input(self) -> bool {
        match self.tool {
            Tool::Image => self.image_encode,
            Tool::Qr => !self.qr_generate,
            _ => false,
        }
    }
    pub fn image_output(self) -> bool {
        match self.tool {
            Tool::Image => !self.image_encode,
            Tool::Qr => self.qr_generate,
            _ => false,
        }
    }
}

#[derive(Clone, Default)]
pub struct Request {
    pub options: Options,
    pub input: String,
    pub bytes: Vec<u8>,
    pub delimiter: String,
}

#[derive(Clone, Default)]
pub struct Output {
    pub http: Option<HttpResponse>,
    pub output: String,
    pub statistics: Statistics,
    pub item_count: usize,
    pub image_bytes: Vec<u8>,
    pub preview_png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub format: String,
}

impl Output {
    pub fn mime(&self) -> &'static str {
        mime(&self.format)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    pub message: String,
    pub line: usize,
    pub column: usize,
    pub range: Range<usize>,
}

impl ToolError {
    fn at(text: &str, offset: usize, message: &str) -> Self {
        let mut start = offset.min(text.len());
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        let end = start + text[start..].chars().next().map_or(0, char::len_utf8);
        let prefix = &text[..start];
        Self {
            message: message.to_owned(),
            line: prefix.bytes().filter(|b| *b == b'\n').count() + 1,
            column: prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
            range: start..end,
        }
    }

    fn new(message: &str) -> Self {
        Self::at("", 0, message)
    }
}

pub fn run(request: &Request) -> Result<Output, ToolError> {
    let opts = request.options;
    if opts.tool != Tool::Image && request.input.len() > MAX_INPUT_BYTES {
        return Err(ToolError::new("Input exceeds 10 MiB"));
    }
    let output = match opts.tool {
        Tool::Table | Tool::Diff | Tool::Cron | Tool::Regex | Tool::BackendConvert | Tool::Hosts | Tool::Env => {
            return Ok(Output::default())
        }
        Tool::Curl => return Err(ToolError::new("Invalid Bash cURL")),
        Tool::Json => json::format(&request.input, opts)?,
        Tool::Text => codec::text(&request.input, opts)?,
        Tool::Time => codec::time(&request.input, opts)?,
        Tool::Image => return picture::convert(request),
        Tool::Password => opts.password.generate()?,
        Tool::Calculator => math::calculate(&request.input)?,
        Tool::Sets => return sets::convert(request),
        Tool::Delimiter => return delimiter::convert(request),
        Tool::Statistics => {
            return Ok(Output {
                statistics: Statistics::count(&request.input),
                ..Default::default()
            })
        }
        Tool::Token => credentials::token(&request.input)?,
        Tool::Qr => return qr::convert(request),
    };
    Ok(Output {
        output,
        ..Output::default()
    })
}
