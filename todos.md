1. [ ] 移除update state修改系统提示词
2. [ ] maybe移除上下文重建，直接构造一个user消息，让模型先读取历史对话更新readme.md和docs，然后继续任务即可
3. [ ] 在Agent开始执行user输入的任务之前记录readme.md、docs中的必要更新文件的修改时间，当Agent完成任务的时候再次检查这些文件的修改时间或者使用前后hash值对比也行，如果这些文件没有修改，则自动构造一条user消息提醒模型根据情况更新readme和docs（不一定全部更新，让模型自己选择）
4. https://chatgpt.com/c/6a194f91-3b54-83ec-b465-81ebac7ff0d2