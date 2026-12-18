use crate::i18n;

/// 引擎使用固定错误文本，界面按当前语言查表。保留已翻译或未知的错误。
pub(super) fn localize(message: &str) -> String {
    let key = match message {
        "Invalid Bash cURL" => "devToolboxCurl.invalid",
        "Unsupported cURL option" => "devToolboxCurl.option",
        "Expected one HTTP or HTTPS URL" => "devToolboxCurl.url",
        "Unsafe cURL input" => "devToolboxCurl.unsafe",
        "System cURL unavailable" => "devToolboxCurl.unavailable",
        "HTTP timeout" => "devToolboxCurl.timeout",
        "HTTP TLS error" => "devToolboxCurl.tls",
        "HTTP request failed" => "devToolboxCurl.network",
        "HTTP response too large" => "devToolboxCurl.size",
        "HTTP response is not UTF-8" => "devToolboxCurl.encoding",
        "Input exceeds 10 MiB" => "devToolboxErrors.inputSize",
        "Expected a Base64 data URI" => "devToolboxErrors.dataUri",
        "Encoded image exceeds the Base64 length limit" => "devToolboxErrors.encodedSize",
        "Image exceeds 10 MiB" => "devToolboxErrors.imageSize",
        "Unrecognized image data" => "devToolboxErrors.unrecognizedImage",
        "Unsupported image format" => "devToolboxErrors.unsupportedImage",
        "Invalid image or image exceeds decoder limits" => "devToolboxErrors.imageDecode",
        "Image dimensions exceed preview limits" => "devToolboxErrors.previewSize",
        "Cannot generate image preview" => "devToolboxErrors.preview",
        "Unexpected content after JSON value" => "devToolboxErrors.trailingContent",
        "Formatted JSON exceeds the size limit" => "devToolboxErrors.formattedSize",
        "Invalid JSON literal" => "devToolboxErrors.literal",
        "Expected a JSON value" => "devToolboxErrors.value",
        "JSON nesting exceeds the limit" => "devToolboxErrors.nesting",
        "Expected a quoted property name" => "devToolboxErrors.propertyName",
        "Expected ':' after property name" => "devToolboxErrors.propertyColon",
        "Expected ',' or '}'" => "devToolboxErrors.endObject",
        "Expected ',' or ']'" => "devToolboxErrors.endArray",
        "Expected four hexadecimal digits" => "devToolboxErrors.hexEscape",
        "Invalid JSON escape" => "devToolboxErrors.jsonEscape",
        "Unescaped control character in JSON string" => "devToolboxErrors.controlCharacter",
        "Unterminated JSON string" => "devToolboxErrors.unclosedString",
        "Expected a decimal digit" => "devToolboxErrors.decimalDigit",
        "Base64 does not contain UTF-8 text" => "devToolboxErrors.base64Text",
        "Expected a hexadecimal digit" => "devToolboxErrors.hexDigit",
        "Expected a \\uXXXX escape" => "devToolboxErrors.unicodeEscape",
        "Missing low surrogate" => "devToolboxErrors.missingLowSurrogate",
        "Invalid low surrogate" => "devToolboxErrors.invalidLowSurrogate",
        "Unexpected low surrogate" => "devToolboxErrors.unexpectedLowSurrogate",
        "Invalid UTF-8 byte sequence" => "devToolboxErrors.utf8",
        "URL contains invalid UTF-8 bytes" => "devToolboxErrors.urlUtf8",
        "Invalid Base64 character" => "devToolboxErrors.base64Character",
        "Invalid Base64 length" => "devToolboxErrors.base64Length",
        "Invalid final Base64 symbol" => "devToolboxErrors.base64End",
        "Invalid Base64 padding" => "devToolboxErrors.base64Padding",
        "Expected a Unix timestamp or ISO 8601 date and time" => "devToolboxErrors.dateTime",
        "This local time does not exist" => "devToolboxErrors.nonexistentTime",
        "Ambiguous local time; specify a UTC offset" => "devToolboxErrors.ambiguousTime",
        "Timestamp out of range" => "devToolboxErrors.timeRange",
        "Select seconds or milliseconds for this timestamp" => "devToolboxErrors.precision",
        "Cannot access local toolbox history" => "devToolboxErrors.historyAccess",
        "Invalid toolbox history index" => "devToolboxErrors.historyIndex",
        "History entry is unavailable" => "devToolboxErrors.historyMissing",
        "Invalid history data" => "devToolboxErrors.historyData",
        "Entry exceeds history size limit" => "devToolboxErrors.historySize",
        _ => return i18n::tr_zh_str(message),
    };
    i18n::t_str(key)
}

#[cfg(test)]
mod tests {
    use super::localize;

    #[test]
    fn translates_engine_errors_and_preserves_other_messages() {
        assert_eq!(
            localize("Expected a JSON value"),
            crate::i18n::t_str("devToolboxErrors.value")
        );
        assert_eq!(localize("Already localized"), "Already localized");
    }
}
