use std::collections::VecDeque;

const MAX_RECENT_USER_INPUTS: usize = 3;

#[derive(Debug, Default, Clone)]
pub(crate) struct RecentUserInputs {
    entries: VecDeque<String>,
}

impl RecentUserInputs {
    pub(crate) fn push(&mut self, input: String) {
        let input = input.trim();
        if input.is_empty() || self.entries.back().is_some_and(|last| last == input) {
            return;
        }
        self.entries.push_back(input.to_string());
        while self.entries.len() > MAX_RECENT_USER_INPUTS {
            self.entries.pop_front();
        }
    }

    pub(crate) fn entries(&self) -> Vec<String> {
        self.entries.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_last_five_and_skip_duplicate_tail() {
        let mut inputs = RecentUserInputs::default();
        inputs.push("request 0".to_string());
        inputs.push("request 0".to_string());
        for index in 1..6 {
            inputs.push(format!("request {index}"));
        }

        assert_eq!(
            inputs.entries(),
            vec![
                "request 1".to_string(),
                "request 2".to_string(),
                "request 3".to_string(),
                "request 4".to_string(),
                "request 5".to_string(),
            ]
        );
    }
}
