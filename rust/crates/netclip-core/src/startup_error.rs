use std::{fmt, io};

#[derive(Debug)]
pub struct BindFailure {
    pub port: u16,
    pub service: &'static str,
    pub source: io::Error,
}
impl fmt::Display for BindFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} 端口 {}：{}", self.service, self.port, self.source)
    }
}
impl std::error::Error for BindFailure {}
pub fn bind_error(port: u16, service: &'static str, source: io::Error) -> io::Error {
    io::Error::new(source.kind(), BindFailure { port, service, source })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bind_context_retains_source() {
        let e = bind_error(49001, "输入", io::Error::from_raw_os_error(10048));
        let context = e.get_ref().unwrap().downcast_ref::<BindFailure>().unwrap();
        assert_eq!(context.port, 49001);
        assert_eq!(context.service, "输入");
        assert_eq!(context.source.raw_os_error(), Some(10048));
    }
}
