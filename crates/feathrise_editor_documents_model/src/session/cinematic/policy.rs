//! 演出设置的字段与操作标识。条件编辑、翻页与校验由演出插件执行。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Every,
    Save,
    Quest,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConditionKind {
    #[default]
    Quest,
    Item,
    Seen,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FinishKind {
    #[default]
    Variable,
    Quest,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ValueKind {
    #[default]
    Number,
    Bool,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    RepeatQuest,
    ConditionTarget,
    Status,
    Stage,
    FinishTarget,
    Value,
    From,
    To,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Repeat(Repeat),
    Condition(ConditionKind),
    Finish(FinishKind),
    Value(ValueKind),
    ConditionAdd,
    ConditionDelete,
    ConditionPrevious,
    ConditionNext,
    Seen,
    FinishAdd,
    FinishDelete,
    FinishPrevious,
    FinishNext,
    Bool,
}
