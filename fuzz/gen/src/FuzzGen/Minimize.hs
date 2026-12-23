-- | Greedy test-case reduction. Given a predicate that recompiles and reruns
-- a program and says whether it still shows the failure, shrink first the
-- statement list (dropping statements, flattening branches, reducing loop
-- trip counts), then unused locals, then expression trees. Every candidate
-- must still type-check and evaluate without UB under the interpreter, so a
-- reduced case is as trustworthy as the original.
module FuzzGen.Minimize
  ( minimizeProgram
  )
where

import Data.IORef
import Data.List (nub)
import Data.Maybe (fromMaybe)
import FuzzGen.Build
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Program

-- | @minimizeProgram t budget stillFails line prog@: @line@ is the first
-- printed line that went wrong, if known. @budget@ bounds the number of
-- predicate calls (each is a compile and a run).
minimizeProgram :: Target -> Int -> (Program -> IO Bool) -> Maybe Int -> Program -> IO Program
minimizeProgram t budget stillFails _line prog0 = do
  calls <- newIORef (0 :: Int)
  let check p
        | not (valid p) = pure False
        | otherwise = do
            n <- readIORef calls
            if n >= budget
              then pure False
              else modifyIORef' calls (+ 1) >> stillFails p
  p1 <- shrinkStmts check prog0
  p2 <- pruneFuncs check p1
  p3 <- pruneVars check p2
  p4 <- shrinkTrees t check p3
  p5 <- pruneFuncs check p4
  p6 <- shrinkFuncs t check p5
  pruneVars check p6
  where
    valid p = case (checkProgram t p, expectedLines t p) of
      (Right (), Right _) -> True
      _ -> False

pruneFuncs :: (Program -> IO Bool) -> Program -> IO Program
pruneFuncs check p = do
  let live = reachable (concatMap stmtCalls (progStmts p))
      pruned = p {progFuncs = [f | f <- progFuncs p, fnName f `elem` live]}
  if length (progFuncs pruned) == length (progFuncs p)
    then pure p
    else do
      ok <- check pruned
      pure (if ok then pruned else p)
  where
    fmap' = [(fnName f, nub (callsOf (fnReturn f) ++ concatMap stmtCalls (fnBody f))) | f <- progFuncs p]
    reachable = go []
      where
        go seen [] = seen
        go seen (x : xs)
          | x `elem` seen = go seen xs
          | otherwise = go (x : seen) (fromMaybe [] (lookup x fmap') ++ xs)

shrinkFuncs :: Target -> (Program -> IO Bool) -> Program -> IO Program
shrinkFuncs t check = loop
  where
    loop p = do
      r <- firstM check [p {progFuncs = fs'} | fs' <- funcCands (progFuncs p)]
      maybe (pure p) loop r
    funcCands fs =
      [take i fs ++ [f'] ++ drop (i + 1) fs | (i, f) <- zip [0 ..] fs, f' <- oneFunc f]
    oneFunc fn =
      [fn {fnBody = []} | not (null (fnBody fn))]
        ++ [fn {fnBody = ss'} | ss' <- stmtCands True (fnBody fn)]
        ++ pruneFuncVars fn
        ++ [fn {fnBody = ss'} | ss' <- mapStmtExprs (shrinkExpr t) (fnBody fn)]
        ++ [fn {fnReturn = r'} | r' <- shrinkExpr t (fnReturn fn)]
    pruneFuncVars fn =
      let close = go []
            where
              go seen [] = seen
              go seen (x : xs)
                | x `elem` seen = go seen xs
                | otherwise = go (x : seen) (fromMaybe [] (lookup x initDepsFn) ++ xs)
          initDepsFn = [(vdName v, maybe [] varsOf (vdInit v)) | v <- fnVars fn]
          used = close (nub (varsOf (fnReturn fn) ++ concatMap stmtVars (fnBody fn)))
          vs' = [v | v <- fnVars fn, vdName v `elem` used]
          plain = [v {vdOpaque = False} | v <- fnVars fn]
       in [fn {fnVars = vs'} | length vs' < length (fnVars fn)]
            ++ [fn {fnVars = plain} | plain /= fnVars fn]

pruneVars :: (Program -> IO Bool) -> Program -> IO Program
pruneVars check p = do
  let funcUsed =
        nub
          (concatMap (\f -> varsOf (fnReturn f) ++ concatMap stmtVars (fnBody f)) (progFuncs p))
      used = close (nub (concatMap stmtVars (progStmts p) ++ funcUsed))
      pruned =
        p
          { progVars = [v | v <- progVars p, vdName v `elem` used]
          , progGlobals = [v | v <- progGlobals p, vdName v `elem` used]
          }
  p' <-
    if length (progVars pruned) == length (progVars p) && length (progGlobals pruned) == length (progGlobals p)
      then pure p
      else do
        ok <- check pruned
        pure (if ok then pruned else p)
  let plain = p' {progVars = [v {vdOpaque = False} | v <- progVars p']}
  if plain == p'
    then pure p'
    else do
      ok <- check plain
      pure (if ok then plain else p')
  where
    initDeps = [(vdName v, maybe [] varsOf (vdInit v)) | v <- progGlobals p ++ progVars p]
    close = go []
      where
        go seen [] = seen
        go seen (x : xs)
          | x `elem` seen = go seen xs
          | otherwise = go (x : seen) (fromMaybe [] (lookup x initDeps) ++ xs)

shrinkStmts :: (Program -> IO Bool) -> Program -> IO Program
shrinkStmts check = loop
  where
    loop p = do
      r <- firstM check [p {progStmts = ss'} | ss' <- stmtCands False (progStmts p)]
      maybe (pure p) loop r

stmtCands :: Bool -> [Stmt] -> [[Stmt]]
stmtCands allowEmpty ss =
  [take i ss ++ drop (i + 1) ss | allowEmpty || length ss > 1, i <- [0 .. length ss - 1]]
    ++ [take i ss ++ repl ++ drop (i + 1) ss | (i, s) <- zip [0 ..] ss, repl <- simplifyStmt s]
  where
    simplifyStmt = \case
      SIf c ts es ->
        [ts | not (null ts)]
          ++ [es | not (null es)]
          ++ [[SIf c ts' es] | ts' <- dropOne ts]
          ++ [[SIf c ts es'] | es' <- dropOne es]
      SFor iv n body ->
        [[SFor iv 1 body] | n > 1]
          ++ [[SFor iv (n - 1) body] | n > 2]
          ++ [[SFor iv n b'] | b' <- dropOne body]
      SSwitch c cases def ->
        [def | not (null def)]
          ++ [body | (_, body) <- cases, not (null body)]
          ++ [[SSwitch c cases' def] | cases' <- dropOneCase]
          ++ [[SSwitch c cases def'] | def' <- dropOne def]
        where
          dropOneCase = [take i cases ++ [(lab, b')] ++ drop (i + 1) cases | (i, (lab, b)) <- zip [0 ..] cases, b' <- dropOne b]
      SWhile c body -> [body] ++ [[SWhile c b'] | b' <- dropOne body]
      SDoWhile body c -> [body] ++ [[SDoWhile b' c] | b' <- dropOne body]
      SLabel _ s -> [[s]]
      _ -> []
    dropOne xs = [take i xs ++ drop (i + 1) xs | length xs > 1, i <- [0 .. length xs - 1]]

shrinkTrees :: Target -> (Program -> IO Bool) -> Program -> IO Program
shrinkTrees t check = loop
  where
    loop p = do
      r <- firstM check [p {progStmts = ss'} | ss' <- mapStmtExprs (shrinkExpr t) (progStmts p)]
      maybe (pure p) loop r

mapStmtExprs :: (Expr -> [Expr]) -> [Stmt] -> [[Stmt]]
mapStmtExprs f ss =
  [take i ss ++ [s'] ++ drop (i + 1) ss | (i, s) <- zip [0 ..] ss, s' <- oneStmt s]
  where
    oneStmt = \case
      SPrint e -> [SPrint e' | e' <- f e]
      SAssign x e -> [SAssign x e' | e' <- f e]
      SIndexAssign a dims idxs e ->
        [SIndexAssign a dims (take j idxs ++ [idx'] ++ drop (j + 1) idxs) e | (j, idx) <- zip [0 ..] idxs, idx' <- f idx]
          ++ [SIndexAssign a dims idxs e' | e' <- f e]
      SDerefAssign p e -> [SDerefAssign p e' | e' <- f e]
      SPtrAssign p pe -> [SPtrAssign p pe' | pe' <- f pe]
      SLvalueAssign lhs rhs ->
        [SLvalueAssign lhs' rhs | lhs' <- f lhs]
          ++ [SLvalueAssign lhs rhs' | rhs' <- f rhs]
      SIf c ts es ->
        [SIf c' ts es | c' <- f c]
          ++ [SIf c ts' es | ts' <- mapStmtExprs f ts]
          ++ [SIf c ts es' | es' <- mapStmtExprs f es]
      SFor iv n body -> [SFor iv n b' | b' <- mapStmtExprs f body]
      SSwitch c cases def ->
        [SSwitch c' cases def | c' <- f c]
          ++ [SSwitch c cases' def | cases' <- mapCases]
          ++ [SSwitch c cases def' | def' <- mapStmtExprs f def]
        where
          mapCases = [take i cases ++ [(lab, b')] ++ drop (i + 1) cases | (i, (lab, b)) <- zip [0 ..] cases, b' <- mapStmtExprs f b]
      SWhile c body -> [SWhile c' body | c' <- f c] ++ [SWhile c b' | b' <- mapStmtExprs f body]
      SDoWhile body c -> [SDoWhile b' c | b' <- mapStmtExprs f body] ++ [SDoWhile body c' | c' <- f c]
      SLabel lab s -> [SLabel lab s' | s' <- concat (mapStmtExprs f [s])]
      _ -> []

-- | Smaller replacements for one node of an expression, largest cuts first.
shrinkExpr :: Target -> Expr -> [Expr]
shrinkExpr t e =
  [ modifyAt path (const r) e
  | (path, n) <- universe e
  , r <- replacements n
  , exprSize r < exprSize n
  ]
  where
    replacements n = case decay (exprType n) of
      TInt k ->
        [adapt k d | (_ : _, d) <- universe n, isInt d]
          ++ [Expr (TInt k) (Var x) | IncDec _ _ x <- [exprNode n]]
          ++ [constExpr t k 0]
      _ -> []
    isInt c = case decay (exprType c) of
      TInt _ -> True
      _ -> False
    adapt k c = if valueKind c == k then c else castExpr k c

firstM :: (a -> IO Bool) -> [a] -> IO (Maybe a)
firstM _ [] = pure Nothing
firstM f (x : xs) = do
  ok <- f x
  if ok then pure (Just x) else firstM f xs
