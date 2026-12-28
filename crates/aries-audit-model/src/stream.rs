//! Bounded SSE framing and validation of a single streamed decision. Neither
//! JSON diagnostics nor provider-supplied error messages leave this module.

use crate::{Failure, Protocol, Usage};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

const MAX_STREAM: usize = 1024 * 1024;
const MAX_TEXT: usize = 4096;

pub(crate) struct Stream {
    sse: Sse,
    state: State,
    output: Output,
}

enum State {
    Responses(Responses),
    Chat { stopped: bool },
    Done,
    Failed,
}

#[derive(Default)]
struct Output {
    id: Option<String>,
    text: String,
    usage: Option<Usage>,
}

impl Stream {
    pub(crate) fn new(protocol: Protocol) -> Self {
        Self {
            sse: Sse::default(),
            state: match protocol {
                Protocol::Responses => State::Responses(Responses::default()),
                Protocol::Chat => State::Chat { stopped: false },
            },
            output: Output::default(),
        }
    }

    pub(crate) fn feed(
        &mut self,
        bytes: &[u8],
        progress: &mut dyn FnMut(usize),
    ) -> Result<(), Failure> {
        let result = self.consume(bytes, progress);
        if result.is_err() {
            self.state = State::Failed;
        }
        result
    }

    fn consume(&mut self, bytes: &[u8], progress: &mut dyn FnMut(usize)) -> Result<(), Failure> {
        require(!matches!(self.state, State::Failed))?;
        if bytes.len() > MAX_STREAM - self.sse.bytes {
            return Err(Failure::TooLarge);
        }
        self.sse.bytes += bytes.len();
        for &byte in bytes {
            if !self.sse.push(byte)? {
                continue;
            }
            let before = self.output.text.len();
            let done = self.dispatch()?;
            if self.output.text.len() != before {
                progress(self.output.text.len());
            }
            if done {
                require(!self.output.text.is_empty())?;
                self.state = State::Done;
            }
            self.sse.data.clear();
            self.sse.event.clear();
        }
        Ok(())
    }

    // Only response.completed (Responses) or [DONE] after stop (Chat) commits.
    fn dispatch(&mut self) -> Result<bool, Failure> {
        let event = self.sse.event.as_str();
        let default_event = matches!(event, "" | "message");
        if self.sse.data == "[DONE]" {
            require(default_event && matches!(self.state, State::Chat { stopped: true }))?;
            return Ok(true);
        }
        let value = parse(&self.sse.data)?;
        if event == "error" || value["type"] == "error" || !value["error"].is_null() {
            return Err(provider_error(&value));
        }
        check_extras(&value)?;
        match &mut self.state {
            State::Responses(response) => {
                let kind = value["type"].as_str().ok_or(Failure::Malformed)?;
                require((default_event || event == kind) && value["choices"].is_null())?;
                response.event(kind, &value, &mut self.output)
            }
            State::Chat { stopped } => {
                require(default_event && value["response"].is_null() && value["output"].is_null())?;
                self.output.chat(&value, stopped)?;
                Ok(false)
            }
            State::Done | State::Failed => Err(Failure::Malformed),
        }
    }

    pub(crate) fn finish(self) -> Result<(String, Usage), Failure> {
        require(!matches!(self.state, State::Failed))?;
        // EOF never substitutes for the blank line committing an SSE event.
        if !matches!(self.state, State::Done)
            || !self.sse.line.is_empty()
            || !self.sse.data.is_empty()
            || !self.sse.event.is_empty()
        {
            return Err(Failure::Truncated);
        }
        Ok((self.output.text, self.output.usage.unwrap_or_default()))
    }
}

#[derive(Default)]
struct Sse {
    bytes: usize,
    line: Vec<u8>,
    after_cr: bool,
    started: bool,
    event: String,
    data: String,
}

impl Sse {
    // Decode only whole lines; CR commits immediately even at a chunk boundary.
    fn push(&mut self, byte: u8) -> Result<bool, Failure> {
        let after_cr = self.after_cr;
        self.after_cr = byte == b'\r';
        if after_cr && byte == b'\n' {
            return Ok(false);
        }
        if !matches!(byte, b'\n' | b'\r') {
            self.line.push(byte);
            return Ok(false);
        }
        let mut line = std::str::from_utf8(&self.line).map_err(|_| Failure::Malformed)?;
        if !self.started {
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
            self.started = true;
        }
        let ready = if line.is_empty() {
            if self.data.is_empty() {
                self.event.clear();
                false
            } else {
                self.data.pop(); // Remove only the final SSE-inserted newline.
                true
            }
        } else {
            let (name, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match name {
                "data" => {
                    self.data.push_str(value);
                    self.data.push('\n');
                }
                "event" => {
                    self.event.clear();
                    self.event.push_str(value);
                }
                _ => {} // Comments, id, retry, and SSE extension fields.
            }
            false
        };
        self.line.clear();
        Ok(ready)
    }
}

impl Output {
    fn append(&mut self, delta: &Value) -> Result<(), Failure> {
        let text = delta.as_str().ok_or(Failure::Malformed)?;
        if text.len() > MAX_TEXT - self.text.len() {
            return Err(Failure::TooLarge);
        }
        self.text.push_str(text);
        Ok(())
    }

    fn check_text(&self, text: &Value) -> Result<(), Failure> {
        let text = text.as_str().ok_or(Failure::Malformed)?;
        if text.len() > MAX_TEXT {
            return Err(Failure::TooLarge);
        }
        require(text == self.text)
    }

    fn chat(&mut self, value: &Value, stopped: &mut bool) -> Result<(), Failure> {
        bind_id(&mut self.id, value.get("id"))?;
        let choices = value["choices"].as_array().ok_or(Failure::Malformed)?;
        if *stopped {
            require(choices.is_empty() && self.usage.is_none())?;
            self.usage = usage(&value["usage"], Protocol::Chat)?;
            return require(self.usage.is_some());
        }
        let [choice] = choices.as_slice() else {
            return Err(Failure::Malformed);
        };
        require(choice["index"] == 0 && choice["message"].is_null() && choice["text"].is_null())?;
        let delta = &choice["delta"];
        check_extras(choice)?;
        check_extras(delta)?;
        require(delta.is_object() && (delta["role"].is_null() || delta["role"] == "assistant"))?;
        match &choice["finish_reason"] {
            Value::Null => {}
            reason if reason == "stop" => *stopped = true,
            reason if reason == "length" => return Err(Failure::Truncated),
            reason if reason == "content_filter" => return Err(Failure::Refused),
            _ => return Err(Failure::Malformed),
        }
        if !value["usage"].is_null() {
            require(*stopped)?;
            self.usage = usage(&value["usage"], Protocol::Chat)?;
        }
        if !delta["content"].is_null() {
            self.append(&delta["content"])?;
        }
        Ok(())
    }
}

// Lifecycle notifications are optional, but any snapshots supplied must agree
// with the same message, part, and delta stream. Reasoning is never appended.
#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    #[default]
    Start,
    Created,
    Queued,
    InProgress,
    Item,
    Part,
    Text,
    TextDone,
    PartDone,
    ItemDone,
}

#[derive(Default)]
struct Responses {
    phase: Phase,
    sequence: Option<u64>,
    item_id: Option<String>,
    index: Option<u64>,
    reasoning_indices: Vec<u64>,
}

impl Responses {
    fn advance(&mut self, phase: Phase) -> Result<(), Failure> {
        require(self.phase < phase || (self.phase == Phase::Text && phase == Phase::Text))?;
        self.phase = phase;
        Ok(())
    }

    fn message_index(&mut self, index: u64) -> Result<(), Failure> {
        require(*self.index.get_or_insert(index) == index)
    }

    fn event(&mut self, kind: &str, value: &Value, out: &mut Output) -> Result<bool, Failure> {
        if let Some(seq) = count(value, "sequence_number")? {
            require(self.sequence.is_none_or(|last| last < seq))?;
            self.sequence = Some(seq);
        }
        let response = &value["response"];
        if kind == "response.failed" {
            return Err(provider_error(value));
        }
        if kind == "response.incomplete" || response["status"] == "incomplete" {
            return Err(
                if response["incomplete_details"]["reason"] == "content_filter" {
                    Failure::Refused
                } else {
                    Failure::Truncated
                },
            );
        }
        if !response["error"].is_null() || response["status"] == "failed" {
            return Err(provider_error(response));
        }
        require(response["incomplete_details"].is_null())?;
        check_extras(response)?;
        bind_id(&mut out.id, response.get("id"))?;
        match kind {
            "response.created" | "response.queued" | "response.in_progress" => {
                self.advance(match kind {
                    "response.created" => Phase::Created,
                    "response.queued" => Phase::Queued,
                    _ => Phase::InProgress,
                })?;
                if let Some(status) = response.get("status") {
                    require(status == "queued" || status == "in_progress")?;
                }
                if let Some(items) = response.get("output") {
                    require(items.as_array().is_some_and(Vec::is_empty))?;
                }
                require(response["usage"].is_null())?;
            }
            "response.completed" => {
                require(response["status"] == "completed")?;
                let items = response["output"].as_array().ok_or(Failure::Malformed)?;
                let mut message = None;
                for (index, item) in items.iter().enumerate() {
                    match item["type"].as_str() {
                        Some("reasoning") => check_status(item, "completed")?,
                        Some("message") if message.is_none() => {
                            self.message_index(index as u64)?;
                            message = Some(item);
                        }
                        _ => return Err(Failure::Malformed),
                    }
                }
                for &index in &self.reasoning_indices {
                    let index = usize::try_from(index).map_err(|_| Failure::Malformed)?;
                    require(items.get(index).is_some_and(|v| v["type"] == "reasoning"))?;
                }
                self.message(message.ok_or(Failure::Malformed)?, true, out)?;
                out.usage = usage(&response["usage"], Protocol::Responses)?;
                return Ok(true);
            }
            "response.refusal.delta" | "response.refusal.done" => return Err(Failure::Refused),
            "response.reasoning_summary_part.added"
            | "response.reasoning_summary_part.done"
            | "response.reasoning_summary_text.delta"
            | "response.reasoning_summary_text.done"
            | "response.reasoning_text.delta"
            | "response.reasoning_text.done" => {
                self.reasoning(value)?;
            }
            "response.output_item.added" | "response.output_item.done" => {
                let item = &value["item"];
                let done = kind == "response.output_item.done";
                if item["type"] == "reasoning" {
                    check_status(item, if done { "completed" } else { "in_progress" })?;
                    self.reasoning(value)?;
                } else {
                    self.advance(if done { Phase::ItemDone } else { Phase::Item })?;
                    if let Some(index) = count(value, "output_index")? {
                        self.message_index(index)?;
                    }
                    self.message(item, done, out)?;
                }
            }
            _ => self.text_event(kind, value, out)?,
        }
        Ok(false)
    }

    fn reasoning(&mut self, value: &Value) -> Result<(), Failure> {
        if let Some(index) = count(value, "output_index")? {
            self.reasoning_indices.push(index);
        }
        Ok(())
    }

    fn message(&mut self, item: &Value, done: bool, out: &Output) -> Result<(), Failure> {
        require(
            item["type"] == "message"
                && (item.get("role").is_none() || item["role"] == "assistant"),
        )?;
        bind_id(&mut self.item_id, item.get("id"))?;
        check_status(item, if done { "completed" } else { "in_progress" })?;
        let content = item["content"].as_array().ok_or(Failure::Malformed)?;
        if !done {
            return require(content.is_empty());
        }
        let [part] = content.as_slice() else {
            return Err(Failure::Malformed);
        };
        check_part(part)?;
        out.check_text(&part["text"])
    }

    fn text_event(&mut self, kind: &str, value: &Value, out: &mut Output) -> Result<(), Failure> {
        bind_id(&mut self.item_id, value.get("item_id"))?;
        if let Some(index) = count(value, "output_index")? {
            self.message_index(index)?;
        }
        require(count(value, "content_index")?.unwrap_or(0) == 0)?;
        match kind {
            "response.content_part.added" => {
                self.advance(Phase::Part)?;
                check_part(&value["part"])?;
                require(value["part"]["text"] == "")
            }
            "response.output_text.delta" => {
                self.advance(Phase::Text)?;
                out.append(&value["delta"])
            }
            "response.output_text.annotation.added" => require(self.phase < Phase::PartDone),
            "response.output_text.done" => {
                self.advance(Phase::TextDone)?;
                out.check_text(&value["text"])
            }
            "response.content_part.done" => {
                self.advance(Phase::PartDone)?;
                check_part(&value["part"])?;
                out.check_text(&value["part"]["text"])
            }
            _ => Err(Failure::Malformed),
        }
    }
}

fn check_extras(value: &Value) -> Result<(), Failure> {
    if value["type"] == "refusal" || !value["refusal"].is_null() {
        return Err(Failure::Refused);
    }
    for key in ["tool_calls", "server_tool_calls", "function_call", "audio"] {
        require(value[key].is_null())?;
    }
    Ok(())
}

fn check_part(part: &Value) -> Result<(), Failure> {
    check_extras(part)?;
    require(part["type"] == "output_text")
}

fn check_status(item: &Value, expected: &str) -> Result<(), Failure> {
    check_extras(item)?;
    if item["status"] == "incomplete" {
        return Err(Failure::Truncated);
    }
    require(item["status"].is_null() || item["status"] == expected)
}

fn bind_id(id: &mut Option<String>, value: Option<&Value>) -> Result<(), Failure> {
    if let Some(value) = value {
        let value = value.as_str().ok_or(Failure::Malformed)?;
        require(!value.is_empty() && id.get_or_insert_with(|| value.to_owned()) == value)?;
    }
    Ok(())
}

fn provider_error(value: &Value) -> Failure {
    for error in [value, &value["error"], &value["response"]["error"]] {
        for key in ["code", "type"] {
            match error[key].as_str() {
                Some("rate_limit_exceeded" | "rate_limit_error" | "rate_limited") => {
                    return Failure::RateLimited;
                }
                Some("content_filter" | "content_policy_violation") => return Failure::Refused,
                _ => {}
            }
        }
    }
    Failure::Server
}

fn count(value: &Value, key: &str) -> Result<Option<u64>, Failure> {
    value
        .get(key)
        .map(|n| n.as_u64().ok_or(Failure::Malformed))
        .transpose()
}

fn usage(value: &Value, protocol: Protocol) -> Result<Option<Usage>, Failure> {
    if value.is_null() {
        return Ok(None);
    }
    require(value.is_object())?;
    let (input, output) = match protocol {
        Protocol::Responses => ("input_tokens", "output_tokens"),
        Protocol::Chat => ("prompt_tokens", "completion_tokens"),
    };
    let input_tokens = count(value, input)?;
    let output_tokens = count(value, output)?;
    let total_tokens = count(value, "total_tokens")?;
    if let Some(total) = total_tokens {
        let sum = input_tokens
            .unwrap_or(0)
            .checked_add(output_tokens.unwrap_or(0))
            .ok_or(Failure::Malformed)?;
        require(
            sum <= total && (input_tokens.is_none() || output_tokens.is_none() || sum == total),
        )?;
    }
    Ok(Some(Usage {
        input_tokens,
        output_tokens,
        total_tokens,
    }))
}

fn require(valid: bool) -> Result<(), Failure> {
    valid.then_some(()).ok_or(Failure::Malformed)
}

// serde_json::Value normally keeps the last duplicate key. Reject ambiguous
// envelopes instead, including duplicate keys inside choices and output items.
struct Unique(Value);

fn parse(data: &str) -> Result<Value, Failure> {
    let Unique(value) = serde_json::from_str(data).map_err(|_| Failure::Malformed)?;
    require(value.is_object())?;
    Ok(value)
}

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Json;
        impl<'de> Visitor<'de> for Json {
            type Value = Unique;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON with unique object keys")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Unique, M::Error> {
                let mut object = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if object.contains_key(&key) {
                        return Err(de::Error::custom("duplicate key"));
                    }
                    object.insert(key, map.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(object)))
            }

            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Unique, S::Error> {
                let mut array = Vec::new();
                while let Some(Unique(value)) = seq.next_element()? {
                    array.push(value);
                }
                Ok(Unique(Value::Array(array)))
            }

            fn visit_bool<E>(self, value: bool) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_unit<E>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_u64<E>(self, value: u64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_f64<E>(self, value: f64) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
            fn visit_str<E>(self, value: &str) -> Result<Unique, E> {
                Ok(Unique(value.into()))
            }
        }
        deserializer.deserialize_any(Json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DELTA: &str = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"x\"}\n\n";
    const STOP: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"x\"},\"finish_reason\":\"stop\"}]}\n\n";
    const DONE: &str = "data: [DONE]\n\n";

    fn run(protocol: Protocol, input: &str) -> Result<(String, Usage), Failure> {
        let mut stream = Stream::new(protocol);
        stream.feed(input.as_bytes(), &mut |_| {})?;
        stream.finish()
    }

    fn frame(value: Value) -> String {
        format!("data: {value}\n\n")
    }

    fn message(text: &str) -> Value {
        json!({"type":"message","role":"assistant","status":"completed","id":"m",
            "content":[{"type":"output_text","text":text}]})
    }

    fn complete(output: Value) -> String {
        frame(
            json!({"type":"response.completed","response":{"status":"completed","output":output}}),
        )
    }

    #[test]
    fn chat_arbitrary_cuts_multiline_and_byte_progress() {
        let input = concat!(
            "\u{feff}: comment\r\nid: 1\r\nretry: 42\r\nevent: message\r\n",
            "data:{\"choices\":\r\n: comment\r\ndata: [{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\r\n\r\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"雪\"},\"finish_reason\":null}],\"usage\":null}\r\r",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\" 🙌 \"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":0,\"completion_tokens\":4}}\n\n",
            "data: [DONE]\r\n\r\n: final comment\n\n"
        );
        for size in [1, 2, 3, 7, 32, input.len()] {
            let mut stream = Stream::new(Protocol::Chat);
            let mut progress = Vec::new();
            for part in input.as_bytes().chunks(size) {
                assert!(stream.feed(part, &mut |n| progress.push(n)).is_ok());
            }
            let Ok((text, usage)) = stream.finish() else {
                panic!("chat rejected")
            };
            assert!(text == "雪 🙌 " && progress == [3, 9]);
            assert!(usage.input_tokens == Some(0) && usage.output_tokens == Some(4));
            assert!(usage.total_tokens.is_none());
        }
    }

    #[test]
    fn deepseek_usage_on_stop_requires_done_and_no_second_usage_or_tools() {
        let text = r#"{"action":"request-quality-check"}"#;
        let mut content = json!({"id":"s", "choices":[{"index":0, "finish_reason":null,
            "delta":{"role":"assistant", "content":text, "reasoning_content":null}}], "usage":null});
        let usage = json!({"prompt_tokens":17, "completion_tokens":9, "total_tokens":26,
            "prompt_cache_hit_tokens":0, "completion_tokens_details":{"reasoning_tokens":0}});
        let stop = frame(
            json!({"id":"s", "choices":[{"index":0,"finish_reason":"stop",
            "delta":{"content":""}}], "usage":usage}),
        );
        let stream = format!(": keep-alive\n\n{}{stop}", frame(content.clone()));
        let (decision, tokens) = run(Protocol::Chat, &format!("{stream}{DONE}")).unwrap();
        assert_eq!(decision, text);
        assert_eq!(
            tokens,
            Usage {
                input_tokens: Some(17),
                output_tokens: Some(9),
                total_tokens: Some(26),
            }
        );
        assert!(run(Protocol::Chat, &stream).is_err());
        let extra = frame(json!({"choices":[],"usage":usage}));
        assert!(run(Protocol::Chat, &format!("{stream}{extra}{DONE}")).is_err());
        content["choices"][0]["delta"]["server_tool_calls"] = json!([{}]);
        assert!(run(Protocol::Chat, &format!("{}{stop}{DONE}", frame(content))).is_err());
    }

    #[test]
    fn responses_lifecycle_reasoning_and_exact_snapshot() {
        let mut input = String::new();
        for event in [
            json!({"type":"response.created","sequence_number":0,"response":{"id":"r","status":"in_progress","output":[]}}),
            json!({"type":"response.in_progress","sequence_number":1,"response":{"id":"r","usage":null}}),
            json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning"}}),
            json!({"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"metadata"}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning"}}),
            json!({"type":"response.output_item.added","output_index":1,"item":{"id":"m","type":"message","role":"assistant","status":"in_progress","content":[]}}),
            json!({"type":"response.content_part.added","item_id":"m","content_index":0,"part":{"type":"output_text","text":""}}),
            json!({"type":"response.output_text.delta","item_id":"m","output_index":1,"delta":"雪"}),
            json!({"type":"response.output_text.delta","delta":""}),
            json!({"type":"response.output_text.delta","delta":"\n"}),
            json!({"type":"response.output_text.done","text":"雪\n"}),
            json!({"type":"response.content_part.done","part":{"type":"output_text","text":"雪\n"}}),
            json!({"type":"response.output_item.done","output_index":1,"item":message("雪\n")}),
            json!({"type":"response.completed","response":{"id":"r","status":"completed","output":[{"type":"reasoning"},message("雪\n")],"usage":{"input_tokens":2,"total_tokens":9}}}),
        ] {
            input.push_str("event: ");
            input.push_str(event["type"].as_str().unwrap());
            input.push('\n');
            input.push_str(&frame(event));
        }
        let mut stream = Stream::new(Protocol::Responses);
        let mut progress = Vec::new();
        for byte in input.as_bytes().chunks(1) {
            assert!(stream.feed(byte, &mut |n| progress.push(n)).is_ok());
        }
        let Ok((text, usage)) = stream.finish() else {
            panic!("response rejected")
        };
        assert!(text == "雪\n" && progress == [3, 4]);
        assert!(usage.input_tokens == Some(2) && usage.total_tokens == Some(9));
        assert!(usage.output_tokens.is_none());
    }

    #[test]
    fn optional_usage_stays_unknown() {
        let response = format!("{DELTA}{}", complete(json!([message("x")])));
        for result in [
            run(Protocol::Responses, &response),
            run(Protocol::Chat, &format!("{STOP}{DONE}")),
        ] {
            let Ok((_, usage)) = result else {
                panic!("minimal stream rejected")
            };
            assert!(
                usage.input_tokens.is_none()
                    && usage.output_tokens.is_none()
                    && usage.total_tokens.is_none()
            );
        }
    }

    #[test]
    fn responses_rejects_extra_output_refusals_and_conflicts() {
        for output in [
            json!([]),
            json!([message("x ")]),
            json!([message("x"), message("x")]),
            json!([message("x"), {"type":"function_call"}]),
            json!([{"type":"message","content":[{"type":"refusal"}]}]),
            json!([{"type":"message","content":[{"type":"output_text","text":"x"},{"type":"output_text","text":""}]}]),
            json!([{"type":"message","role":"user","content":[{"type":"output_text","text":"x"}]}]),
        ] {
            assert!(run(Protocol::Responses, &format!("{DELTA}{}", complete(output))).is_err());
        }
        let end = complete(json!([message("x")]));
        for event in [
            json!({"type":"response.output_text.done","text":"y"}),
            json!({"type":"response.output_text.delta","item_id":"other","delta":""}),
            json!({"type":"response.output_text.delta","output_index":1,"delta":""}),
            json!({"type":"response.output_text.delta","content_index":1,"delta":""}),
            json!({"type":"response.output_item.added","item":{"type":"function_call"}}),
            json!({"type":"response.function_call_arguments.delta","delta":""}),
            json!({"type":"response.output_text.delta","delta":"","choices":[]}),
        ] {
            assert!(
                run(
                    Protocol::Responses,
                    &format!("{DELTA}{}{end}", frame(event))
                )
                .is_err()
            );
        }
        assert!(run(Protocol::Responses, &end).is_err());
        assert!(run(Protocol::Responses, &format!("{DELTA}{end}{DELTA}")).is_err());
        assert!(
            run(
                Protocol::Responses,
                &format!("event: response.completed\n{DELTA}{end}")
            )
            .is_err()
        );
    }

    #[test]
    fn completed_event_requires_completed_status_and_unambiguous_message() {
        for response in [
            json!({"output":[message("x")]}),
            json!({"status":"in_progress","output":[message("x")]}),
            json!({"status":"completed","output":[message("x")],"error":{"code":"server_error"}}),
            json!({"status":"completed","output":[message("x")],"incomplete_details":{"reason":"max_output_tokens"}}),
            json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"x"}],"tool_calls":[{}]}]}),
        ] {
            let end = frame(json!({"type":"response.completed","response":response}));
            assert!(run(Protocol::Responses, &format!("{DELTA}{end}")).is_err());
        }
    }

    #[test]
    fn chat_rejects_ambiguous_choices_or_termination() {
        let choice = json!({"index":0,"delta":{"content":"x"},"finish_reason":"stop"});
        for choices in [
            json!([choice, choice]),
            json!([{ "index":1,"delta":{"content":"x"},"finish_reason":"stop"}]),
            json!([{"delta":{"content":"x"},"finish_reason":"stop"}]),
            json!([{"index":0,"delta":{"content":"x"}}]),
            json!([{"index":0,"delta":{"content":"x","function_call":{}},"finish_reason":"stop"}]),
            json!([{"index":0,"delta":{"content":"x","tool_calls":[{}]},"finish_reason":"stop"}]),
            json!([{"index":0,"delta":{"content":"x","refusal":"no"},"finish_reason":"stop"}]),
        ] {
            let chunk = frame(json!({"choices":choices}));
            assert!(run(Protocol::Chat, &format!("{chunk}{DONE}")).is_err());
        }
        for reason in [
            "length",
            "tool_calls",
            "function_call",
            "content_filter",
            "other",
        ] {
            assert!(
                run(
                    Protocol::Chat,
                    &format!("{}{DONE}", STOP.replace("stop", reason))
                )
                .is_err()
            );
        }
        let usage = frame(json!({"choices":[],"usage":{"total_tokens":2}}));
        for bad in [
            format!("{usage}{STOP}{DONE}"),
            format!("{STOP}{usage}{usage}{DONE}"),
            format!("{STOP}{STOP}{DONE}"),
            format!("{STOP}{DONE}{DONE}"),
        ] {
            assert!(run(Protocol::Chat, &bad).is_err());
        }
    }

    #[test]
    fn malformed_usage_is_not_silently_discarded() {
        for usage in [
            json!([]),
            json!({"prompt_tokens":"1"}),
            json!({"total_tokens":-1}),
            json!({"completion_tokens":null}),
            json!({"completion_tokens":1.5}),
            json!({"prompt_tokens":2,"total_tokens":1}),
        ] {
            let chunk = frame(json!({"choices":[],"usage":usage}));
            assert!(matches!(
                run(Protocol::Chat, &format!("{STOP}{chunk}{DONE}")),
                Err(Failure::Malformed)
            ));
        }
        let end = frame(
            json!({"type":"response.completed","response":{"status":"completed","output":[message("x")],"usage":{"input_tokens":false}}}),
        );
        assert!(matches!(
            run(Protocol::Responses, &format!("{DELTA}{end}")),
            Err(Failure::Malformed)
        ));
    }

    #[test]
    fn provider_failures_are_classified_without_forwarding_details() {
        let responses = |event| run(Protocol::Responses, &frame(event));
        assert!(matches!(
            responses(
                json!({"type":"response.failed","response":{"error":{"code":"rate_limit_exceeded","message":"detail"}}})
            ),
            Err(Failure::RateLimited)
        ));
        assert!(matches!(
            responses(json!({"type":"error","message":"detail"})),
            Err(Failure::Server)
        ));
        assert!(matches!(
            responses(json!({"type":"response.incomplete"})),
            Err(Failure::Truncated)
        ));
        assert!(matches!(
            responses(json!({"type":"response.refusal.delta","delta":"detail"})),
            Err(Failure::Refused)
        ));
        assert!(matches!(
            run(
                Protocol::Chat,
                &frame(json!({"error":{"type":"rate_limit_error"}}))
            ),
            Err(Failure::RateLimited)
        ));
    }

    #[test]
    fn eof_does_not_commit_unfinished_events() {
        for bad in [
            String::new(),
            STOP.to_owned(),
            format!("{STOP}data: [DONE]\n"),
            format!("{STOP}{DONE}data: "),
        ] {
            assert!(matches!(run(Protocol::Chat, &bad), Err(Failure::Truncated)));
        }
        assert!(matches!(
            run(Protocol::Responses, DELTA),
            Err(Failure::Truncated)
        ));
    }

    #[test]
    fn bad_utf8_json_or_duplicate_keys_poison_the_stream() {
        for bad in [
            b":\xff\n\n".as_slice(),
            b"data: {\n\n",
            b"data: {\"choices\":[{\"index\":1,\"index\":0,\"delta\":{}}]}\n\n",
        ] {
            let mut stream = Stream::new(Protocol::Chat);
            assert!(matches!(
                stream.feed(bad, &mut |_| {}),
                Err(Failure::Malformed)
            ));
            assert!(stream.feed(STOP.as_bytes(), &mut |_| {}).is_err());
            assert!(stream.finish().is_err());
        }
    }

    #[test]
    fn wire_and_text_limits_are_inclusive_and_cumulative() {
        let mut stream = Stream::new(Protocol::Chat);
        let comment = format!(
            ":{}\n",
            "x".repeat(MAX_STREAM - STOP.len() - DONE.len() - 2)
        );
        assert!(stream.feed(comment.as_bytes(), &mut |_| {}).is_ok());
        assert!(
            stream
                .feed(format!("{STOP}{DONE}").as_bytes(), &mut |_| {})
                .is_ok()
        );
        assert!(matches!(
            stream.feed(b"\n", &mut |_| {}),
            Err(Failure::TooLarge)
        ));
        let mut stream = Stream::new(Protocol::Responses);
        let full =
            frame(json!({"type":"response.output_text.delta","delta":"é".repeat(MAX_TEXT / 2)}));
        let mut size = 0;
        assert!(stream.feed(full.as_bytes(), &mut |n| size = n).is_ok());
        assert!(size == MAX_TEXT);
        assert!(matches!(
            stream.feed(DELTA.as_bytes(), &mut |_| panic!("unexpected progress")),
            Err(Failure::TooLarge)
        ));
    }
}
