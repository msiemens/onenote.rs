/// A GUID literal, parsed at compile time.
macro_rules! guid {
    ($value:literal) => {
        crate::shared::guid::Guid(uuid::uuid!($value))
    };
}

macro_rules! exguid {
    ({{$guid:tt} , $n:literal}) => {
        crate::fsshttpb::data::exguid::ExGuid::from_guid(guid!($guid), $n)
    };
}

macro_rules! parser_error {
    ($kind:tt , $( $message:tt )* ) => {
        crate::errors::ErrorKind::$kind(
            format!("{} (in {}:{})", format!($( $message )*), file!(), line!()).into()
        )
    };
}

macro_rules! onestore_parse_error {
    ($( $message:tt )* ) => {
        parser_error!(
            MalformedOneStoreData,
            $( $message )*
        )
    };
}

macro_rules! warn {
    ($ctx:tt, $( $args:tt )*) => {
        $ctx.report.push_warning(crate::warn::Warning::new($ctx.page.clone(), format!($( $args )*)));

        #[allow(clippy::disallowed_macros)]
        {
            log::warn!($( $args )*);
        }
    };
}

#[cfg(test)]
mod test {
    use crate::fsshttpb::data::exguid::ExGuid;
    use crate::shared::guid::Guid;

    #[test]
    fn parse_guid() {
        let guid = guid!("1A5A319C-C26B-41AA-B9C5-9BD8C44E07D4");

        assert_eq!(
            guid,
            Guid::from_str("1A5A319C-C26B-41AA-B9C5-9BD8C44E07D4").unwrap()
        );
    }

    #[test]
    fn parse_exguid() {
        let guid = exguid!({{"1A5A319C-C26B-41AA-B9C5-9BD8C44E07D4"}, 1});

        assert_eq!(
            guid,
            ExGuid::from_guid(
                Guid::from_str("1A5A319C-C26B-41AA-B9C5-9BD8C44E07D4").unwrap(),
                1
            )
        );
    }
}
