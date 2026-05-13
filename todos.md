1. [ ] 判断模型是否结束，应该
2. if model_output.tool_calls.is_empty() {
   final_answer = model_output.assistant_content.clone();
   self.emit("turn_end", json!({"turn": turn_num, "is_final": true, "final_answer": final_answer, "stop_reason": "no_tool_calls"}));
   break;
   }